use crate::{
    generation::{
        error,
        stream::{
            encode::{Class, Encode, Visible, classify, sse},
            fold::{Builder, Tail},
            native::{Context, Result},
            track,
        },
    },
    interactions::{content, response},
};
use gyrcora_ir::generation::{
    Citation, Content, Delta, EventBody, Execution, GenerationError, Item, ItemBody, Json, Output,
    PartIndex, ToolCall, ToolDelta, ToolInput,
};
use serde_json::{Value, json};

/// Items may overlap, because every event names its step.
#[derive(Default)]
pub(crate) struct Encoder {
    /// The resource as it was announced.
    created: Value,
    next: u64,
    open: Vec<(usize, Current)>,
    /// Hosted calls written without a result, with the ID of their step.
    waiting: Vec<(Item, String)>,
    tail: Tail,
}

/// Steps start with their first content, so empty ones are never written.
enum Current {
    /// The text is kept to work out where a citation belongs.
    Message {
        step: Option<u64>,
        part: usize,
        text: String,
    },
    Reasoning {
        step: Option<u64>,
        visible: Visible,
    },
    Call(u64),
    Whole(Box<Builder>),
}

fn send(event: Value, out: &mut Vec<u8>) {
    sse(event["event_type"].as_str(), &event, out);
}

fn delta(step: u64, delta: Value, out: &mut Vec<u8>) {
    send(
        json!({ "event_type": "step.delta", "index": step, "delta": delta }),
        out,
    );
}

fn text(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn summary(text: &str) -> Value {
    json!({ "type": "thought_summary", "content": { "type": "text", "text": text } })
}

fn sealed(signature: Value) -> Value {
    json!({ "type": "thought_signature", "signature": signature })
}

fn stop(step: u64, out: &mut Vec<u8>) {
    send(json!({ "event_type": "step.stop", "index": step }), out);
}

impl Encoder {
    fn start(&mut self, step: Value, out: &mut Vec<u8>) -> u64 {
        let index = self.next;
        self.next += 1;
        send(
            json!({ "event_type": "step.start", "index": index, "step": step }),
            out,
        );
        index
    }

    fn find(&mut self, item: usize) -> Result<&mut Current> {
        let open = self.open.iter_mut().find(|(open, _)| *open == item);
        open.map(|(_, current)| current)
            .ok_or_else(|| error("stream", "event for an item that is not open"))
    }

    /// The step of an open item, which starts now if nothing was written yet.
    fn step(&mut self, item: usize, out: &mut Vec<u8>) -> Result<u64> {
        let (known, kind) = match self.find(item)? {
            Current::Message { step, .. } => (*step, "model_output"),
            Current::Reasoning { step, .. } => (*step, "thought"),
            Current::Call(step) => (Some(*step), ""),
            Current::Whole(_) => return Err(error("stream", "the item is not streamed")),
        };
        if let Some(step) = known {
            return Ok(step);
        }
        let index = self.start(json!({ "type": kind }), out);
        if let Current::Message { step, .. } | Current::Reasoning { step, .. } = self.find(item)? {
            *step = Some(index);
        }
        Ok(index)
    }

    fn text(
        &mut self,
        item: usize,
        piece: &str,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if piece.is_empty() {
            return Ok(());
        }
        cx.hold(piece.len())?;
        let step = self.step(item, out)?;
        if let Current::Message { text, .. } = self.find(item)? {
            text.push_str(piece);
        }
        delta(step, text(piece), out);
        Ok(())
    }

    /// Annotations belong to an open step. Nothing can be added to one that has stopped.
    fn cite(
        &mut self,
        at: &PartIndex,
        citations: Vec<Citation>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) {
        if citations.is_empty() {
            return;
        }
        let open = self.open.iter().find(|(item, _)| *item == at.item.item);
        let open = match open {
            Some((_, Current::Message { step, part, text })) if *part == at.part => {
                step.map(|step| (step, text))
            }
            _ => None,
        };
        let Some((step, text)) = open else {
            let reason = "the sources came after the step they belong to";
            return cx.report.loss("annotations", reason);
        };
        let annotations = content::cite(citations, text, &mut cx.report);
        let native = json!({ "type": "text_annotation_delta", "annotations": annotations });
        delta(step, native, out);
    }

    fn delta(
        &mut self,
        at: &PartIndex,
        piece: Delta,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let (item, part) = (at.item.item, at.part);
        if let Delta::Citation(citation) = piece {
            self.cite(at, vec![citation], cx, out);
            return Ok(());
        }
        let shown = match (self.find(item)?, piece) {
            (Current::Whole(builder), piece) => return builder.delta(part, piece, cx),
            (Current::Reasoning { visible, .. }, piece) => visible.text(piece, cx),
            (_, Delta::Text { text, logprobs }) => {
                if !logprobs.is_empty() {
                    let reason = "the client has no token probabilities";
                    cx.report.loss("logprobs", reason);
                }
                return self.text(item, &text, cx, out);
            }
            (_, Delta::Refusal(text)) => {
                let reason = "the refusal reads as ordinary text";
                cx.report.loss("refusal", reason);
                return self.text(item, &text, cx, out);
            }
            _ => {
                let reason = "content without an equivalent";
                cx.report.loss("delta", reason);
                None
            }
        };
        if let Some(piece) = shown.filter(|piece| !piece.is_empty()) {
            let step = self.step(item, out)?;
            delta(step, summary(&piece), out);
        }
        Ok(())
    }

    /// Complete steps still use the deltas that clients read their content from.
    fn whole(&mut self, item: Item, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        // Calls and results of hosted tools can be nested in one message.
        let mut items = crate::generation::response::items::flatten(vec![item]);
        let call = self
            .waiting
            .iter()
            .position(|(call, _)| answered(call, &items));
        let call = call.map(|at| self.waiting.swap_remove(at));
        let known = call.map(|(call, id)| {
            join(call, &mut items);
            id
        });
        let waiting = match items.as_slice() {
            [call] if known.is_none() => hosted_call(call),
            _ => None,
        };
        let mut steps = response::items(items, &mut cx.report)?;
        if let Some(id) = known
            && !steps.is_empty()
        {
            steps.remove(0);
            if let Some(result) = steps.first_mut() {
                result["call_id"] = id.into();
            }
        }
        if let (Some(call), Some(id)) = (waiting, steps.first().and_then(|s| s["id"].as_str())) {
            cx.hold(steps[0].to_string().len())?;
            self.waiting.push((call, id.to_owned()));
        }
        for mut native in steps {
            let kind = native["type"].as_str().unwrap_or_default().to_owned();
            let mut deltas = Vec::new();
            match kind.as_str() {
                "model_output" => {
                    for mut block in list(native["content"].take()) {
                        let annotations = block["annotations"].take();
                        match block["text"].as_str() {
                            Some(piece) => deltas.push(text(piece)),
                            None => {
                                if let Some(fields) = block.as_object_mut() {
                                    fields.remove("annotations");
                                }
                                deltas.push(block);
                            }
                        }
                        if annotations.is_array() {
                            deltas.push(json!({
                                "type": "text_annotation_delta", "annotations": annotations,
                            }));
                        }
                    }
                    native = json!({ "type": kind });
                }
                "thought" => {
                    for block in list(native["summary"].take()) {
                        deltas.push(summary(block["text"].as_str().unwrap_or_default()));
                    }
                    let signature = native["signature"].take();
                    if signature.is_string() {
                        deltas.push(sealed(signature));
                    }
                    native = json!({ "type": kind });
                }
                "function_call" => {
                    let arguments = std::mem::replace(&mut native["arguments"], json!({}));
                    deltas.push(json!({
                        "type": "arguments_delta", "arguments": arguments.to_string(),
                    }));
                }
                _ => {}
            }
            let index = self.start(native, out);
            for piece in deltas {
                delta(index, piece, out);
            }
            stop(index, out);
        }
        Ok(())
    }

    fn started(
        &mut self,
        item: Item,
        at: usize,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let current = match &item.body {
            ItemBody::Message(_) => Current::Message {
                step: None,
                part: 0,
                text: String::new(),
            },
            ItemBody::Reasoning(_) => Current::Reasoning {
                step: None,
                visible: Visible::default(),
            },
            ItemBody::ToolCall(call)
                if !matches!(call.input, ToolInput::Text(_))
                    && !matches!(call.execution, Execution::Server) =>
            {
                let head = track::tool_head(&item, call);
                let step = response::items(vec![head], &mut cx.report)?.pop();
                let step = step.ok_or_else(|| error("step", "the call was not encoded"))?;
                Current::Call(self.start(step, out))
            }
            _ => Current::Whole(Box::new(Builder::new(item))),
        };
        self.open.push((at, current));
        Ok(())
    }

    fn done(
        &mut self,
        at: usize,
        snapshot: Option<Box<Item>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let Some(open) = self.open.iter().position(|(open, _)| *open == at) else {
            return match snapshot {
                Some(item) => self.whole(*item, cx, out),
                None => Ok(()),
            };
        };
        if let (_, Current::Reasoning { .. } | Current::Call(_)) = &self.open[open]
            && let Some(item) = snapshot
        {
            // Only a signature is left. The rest would repeat what was streamed.
            let steps = response::items(vec![*item], &mut cx.report)?;
            for mut native in steps {
                let signature = native["signature"].take();
                if signature.is_string() {
                    let step = self.step(at, out)?;
                    delta(step, sealed(signature), out);
                }
            }
            return self.close(open, out);
        }
        if let (_, Current::Whole(_)) = &self.open[open] {
            if let Current::Whole(builder) = self.open.swap_remove(open).1 {
                return self.whole(builder.finish(snapshot), cx, out);
            }
            return Ok(());
        }
        self.close(open, out)
    }

    fn close(&mut self, open: usize, out: &mut Vec<u8>) -> Result<()> {
        let step = match self.open.swap_remove(open).1 {
            Current::Message { step, .. } | Current::Reasoning { step, .. } => step,
            Current::Call(step) => Some(step),
            Current::Whole(_) => None,
        };
        if let Some(step) = step {
            stop(step, out);
        }
        Ok(())
    }

    fn complete(
        &mut self,
        snapshot: Option<Box<Output>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let mut body = cx.encode(self.tail.complete(snapshot))?;
        if let Some(created) = self.created.get("created") {
            body["created"] = created.clone();
            // The upstream may report a time before the client's stream began.
            if body["updated"].as_str() < created.as_str() {
                body["updated"] = created.clone();
            }
        }
        send(
            json!({ "event_type": "interaction.completed", "interaction": body }),
            out,
        );
        out.extend_from_slice(b"event: done\ndata: [DONE]\n\n");
        Ok(())
    }
}

/// What the result of a hosted call has to know about it.
fn hosted_call(item: &Item) -> Option<Item> {
    let body = match &item.body {
        ItemBody::ToolCall(call) if matches!(call.execution, Execution::Server) => {
            ItemBody::ToolCall(ToolCall {
                call_id: call.call_id.clone(),
                tool: call.tool.clone(),
                execution: Execution::Server,
                input: match &call.input {
                    ToolInput::Search { queries } => ToolInput::Search {
                        queries: queries.clone(),
                    },
                    ToolInput::Arguments(json) | ToolInput::Object(Json(json)) => {
                        ToolInput::Object(Json(json.clone()))
                    }
                    _ => return None,
                },
                signature: None,
            })
        }
        ItemBody::Message(message) => match message.content.as_slice() {
            [part] => match &part.body {
                Content::ExecutableCode { language, code } => {
                    let code = Content::ExecutableCode {
                        language: language.clone(),
                        code: code.clone(),
                    };
                    return Some(track::message(None, None, vec![track::part(code)]));
                }
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    };
    Some(Item {
        id: None,
        status: None,
        body,
    })
}

/// Whether the items start with the result of an earlier call.
fn answered(call: &Item, items: &[Item]) -> bool {
    match (&call.body, items.first().map(|item| &item.body)) {
        (ItemBody::ToolCall(call), Some(ItemBody::ToolResult(result))) => {
            call.call_id.is_some() && call.call_id == result.call_id
        }
        (ItemBody::Message(_), Some(ItemBody::Message(message))) => matches!(
            message.content.first().map(|part| &part.body),
            Some(Content::CodeResult { .. })
        ),
        _ => false,
    }
}

/// Results are encoded next to their call, which holds what they do not repeat.
fn join(call: Item, items: &mut Vec<Item>) {
    match (call.body, items.first_mut().map(|item| &mut item.body)) {
        (ItemBody::Message(code), Some(ItemBody::Message(message))) => {
            message.content.splice(0..0, code.content);
        }
        (body, _) => items.insert(
            0,
            Item {
                id: call.id,
                status: call.status,
                body,
            },
        ),
    }
}

fn list(value: Value) -> Vec<Value> {
    match value {
        Value::Array(list) => list,
        _ => Vec::new(),
    }
}

impl Encode for Encoder {
    fn event(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::Started { .. } => {
                self.created = response::envelope(&cx.options, None);
                let event = json!({
                    "event_type": "interaction.created", "interaction": self.created,
                });
                send(event, out);
            }
            EventBody::Status(_) if self.created.is_null() => {}
            EventBody::Status(_) => send(
                json!({
                    "event_type": "interaction.status_update", "status": "in_progress",
                    "interaction_id": cx.options.response_id,
                }),
                out,
            ),
            EventBody::ItemStarted { at, .. } | EventBody::ItemDone { at, .. }
                if at.candidate != 0 =>
            {
                return Err(error("candidates", "the client has a single answer"));
            }
            EventBody::ItemStarted { at, item } => self.started(*item, at.item, cx, out)?,
            EventBody::PartStarted { at, part } => {
                if let Current::Whole(builder) = self.find(at.item.item)? {
                    builder.part_started(*part);
                }
            }
            EventBody::Delta { at, delta } => {
                self.delta(&at, delta, cx, out)?;
            }
            EventBody::ToolDelta {
                at, delta: piece, ..
            } => match (self.find(at.item)?, piece) {
                (Current::Whole(builder), piece) => builder.tool_delta(piece, cx)?,
                (Current::Call(step), ToolDelta::Arguments(json)) => {
                    let json = std::str::from_utf8(&json)
                        .map_err(|_| error("arguments", "tool input is not UTF-8"))?;
                    let native = json!({ "type": "arguments_delta", "arguments": json });
                    delta(*step, native, out);
                }
                _ => return Err(error("stream", "delta does not match its tool call")),
            },
            EventBody::PartDone { at, snapshot } => {
                let item = at.item.item;
                if let Current::Whole(builder) = self.find(item)? {
                    builder.part_done(at.part, snapshot);
                    return Ok(());
                }
                let mut signature = None;
                if let Some(part) = snapshot {
                    signature = part.signature;
                    self.cite(&at, part.citations, cx, out);
                }
                // Citations count from the start of a step, so every part has its own.
                if let Current::Message { step, part, text } = self.find(item)? {
                    text.clear();
                    *part = at.part + 1;
                    if let Some(step) = step.take() {
                        stop(step, out);
                    }
                }
                if signature.is_some() {
                    let mut item = track::reasoning(None);
                    if let ItemBody::Reasoning(thought) = &mut item.body {
                        thought.encrypted = signature;
                    }
                    self.whole(item, cx, out)?;
                }
            }
            EventBody::ItemDone { at, snapshot } => self.done(at.item, snapshot, cx, out)?,
            EventBody::CandidateDone { candidate, finish } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => self.complete(snapshot, cx, out)?,
            EventBody::Failed(failure) => self.fail(&failure, cx, out),
        }
        Ok(())
    }

    fn fail(&mut self, failure: &GenerationError, _: &mut Context, out: &mut Vec<u8>) {
        let code = match classify(failure) {
            Class::RateLimit => "resource_exhausted",
            Class::Overloaded => "unavailable",
            Class::Overflow | Class::Invalid => "invalid_argument",
            Class::Other => "internal",
        };
        let error = json!({ "code": code, "message": failure.message });
        send(json!({ "event_type": "error", "error": error }), out);
    }
}
