//! Responses repeats all content in its finished parts, items and response, so the
//! whole output stays in memory until the end.
use super::{
    Class, Encode, Tail, chat::logprob, classify, overflow, seconds, sse, text_input, track,
};
use crate::generation::{
    id,
    response::{self, responses_annotation as annotation},
    stream::{
        error,
        native::{Context, Result},
    },
};
use bytes::Bytes;
use gyrcora_ir::generation::*;
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub struct Encoder {
    created: u64,
    sequence: u64,
    /// The client-visible response before any output, reused for failures. The settings
    /// of the request are not repeated here.
    response: Value,
    output: Vec<Value>,
    open: Vec<(usize, Open)>,
    /// Finished messages and their place in the output. Citations can still follow.
    messages: Vec<(usize, usize)>,
    tail: Tail,
}

struct Open {
    index: usize,
    /// The native item, completed in place when it ends.
    item: Value,
    state: State,
    signatures: Vec<(usize, Sealed)>,
}

enum State {
    Message(Option<Text>),
    Reasoning {
        text: Vec<String>,
        summary: Vec<String>,
    },
    Tool {
        input: Vec<u8>,
        custom: bool,
        signature: Option<Sealed>,
    },
}

struct Text {
    part: usize,
    refusal: bool,
    text: String,
    logprobs: Vec<Value>,
    citations: Vec<Citation>,
}

impl Encoder {
    pub fn new() -> Self {
        Self {
            created: seconds(),
            sequence: 0,
            response: Value::Null,
            output: Vec::new(),
            open: Vec::new(),
            messages: Vec::new(),
            tail: Tail::default(),
        }
    }

    fn send(&mut self, name: &str, mut event: Value, out: &mut Vec<u8>) {
        self.write(name, &mut event, out);
    }

    fn write(&mut self, name: &str, event: &mut Value, out: &mut Vec<u8>) {
        event["type"] = name.into();
        event["sequence_number"] = self.sequence.into();
        self.sequence += 1;
        sse(Some(name), event, out);
    }

    fn started(&mut self, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        let mut body = cx.encode(Output::default())?;
        body["created_at"] = self.created.into();
        body["status"] = "in_progress".into();
        body["output"] = json!([]);
        body["usage"] = Value::Null;
        if let Some(body) = body.as_object_mut() {
            body.remove("completed_at");
        }
        self.response = body.clone();
        cx.options.settings.clone().apply(&mut body);
        let mut event = json!({});
        event["response"] = body;
        self.write("response.created", &mut event, out);
        self.write("response.in_progress", &mut event, out);
        Ok(())
    }

    /// Nothing follows this event, so it takes the settings.
    fn last(&mut self, name: &str, mut response: Value, cx: &mut Context, out: &mut Vec<u8>) {
        std::mem::take(&mut cx.options.settings).apply(&mut response);
        let mut event = json!({});
        event["response"] = response;
        self.write(name, &mut event, out);
    }

    fn find(&mut self, at: &ItemIndex) -> Result<usize> {
        let open = self.open.iter().position(|(item, _)| *item == at.item);
        open.ok_or_else(|| error("stream", "event for an item that is not open"))
    }

    /// Announce an item and reserve its place in the output.
    fn add(&mut self, item: Value, out: &mut Vec<u8>) -> usize {
        let index = self.output.len();
        self.output.push(Value::Null);
        let event = json!({"output_index": index, "item": item});
        self.send("response.output_item.added", event, out);
        index
    }

    fn finish(&mut self, index: usize, item: Value, out: &mut Vec<u8>) {
        self.output[index] = item.clone();
        let event = json!({"output_index": index, "item": item});
        self.send("response.output_item.done", event, out);
    }

    fn start(
        &mut self,
        at: ItemIndex,
        mut item: Item,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let (native, state) = match &item.body {
            ItemBody::Message(message) => {
                let mut native = json!({
                    "type": "message", "role": "assistant", "status": "in_progress",
                    "id": item.id.unwrap_or_else(|| id("msg_")), "content": [],
                });
                if let Some(phase) = &message.phase {
                    native["phase"] = phase.as_str().into();
                }
                (native, State::Message(None))
            }
            ItemBody::Reasoning(_) => {
                let native = json!({
                    "type": "reasoning", "summary": [],
                    "id": item.id.unwrap_or_else(|| id("rs_")),
                });
                let state = State::Reasoning {
                    text: Vec::new(),
                    summary: Vec::new(),
                };
                (native, state)
            }
            ItemBody::ToolCall(call) => {
                let custom = text_input(&item.body);
                let mut head = track::tool_head(&item, call);
                // Kept with the finished arguments instead.
                let signature = match &mut head.body {
                    ItemBody::ToolCall(head) => head.signature.take(),
                    _ => None,
                };
                let prefix = if custom { "ctc_" } else { "fc_" };
                head.id = item.id.take().or_else(|| Some(id(prefix)));
                let native = cx.encode_pieces(head)?.into_iter().next();
                let mut native =
                    native.ok_or_else(|| error("output", "the tool call was not encoded"))?;
                native["status"] = "in_progress".into();
                native[if custom { "input" } else { "arguments" }] = "".into();
                let state = State::Tool {
                    input: Vec::new(),
                    custom,
                    signature,
                };
                (native, state)
            }
            _ => return Err(error("stream", "this item cannot be streamed")),
        };
        let index = self.add(native.clone(), out);
        self.open.push((
            at.item,
            Open {
                index,
                item: native,
                state,
                signatures: Vec::new(),
            },
        ));
        Ok(())
    }

    fn delta(
        &mut self,
        at: &PartIndex,
        delta: Delta,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let n = self.find(&at.item)?;
        let open = &mut self.open[n].1;
        let mut event = json!({"item_id": open.item["id"], "output_index": open.index});
        let name = match (&mut open.state, delta) {
            (State::Message(Some(part)), Delta::Text { text, logprobs }) => {
                cx.hold(text.len())?;
                part.text.push_str(&text);
                let logprobs: Vec<_> = logprobs.iter().map(logprob).collect();
                event["content_index"] = at.part.into();
                event["delta"] = text.into();
                event["logprobs"] = logprobs.clone().into();
                part.logprobs.extend(logprobs);
                "response.output_text.delta"
            }
            (State::Message(Some(part)), Delta::Refusal(text)) => {
                cx.hold(text.len())?;
                part.text.push_str(&text);
                event["content_index"] = at.part.into();
                event["delta"] = text.into();
                "response.refusal.delta"
            }
            // Positions refer to the whole part, so annotations wait for its end.
            (State::Message(Some(part)), Delta::Citation(citation)) if part.part == at.part => {
                part.citations.push(citation);
                return Ok(());
            }
            (State::Reasoning { text: all, .. }, Delta::Reasoning(text)) => {
                cx.hold(text.len())?;
                let part = at.part.min(all.len());
                match all.get_mut(part) {
                    Some(all) => all.push_str(&text),
                    None => all.push(text.clone()),
                }
                event["content_index"] = part.into();
                event["delta"] = text.into();
                "response.reasoning_text.delta"
            }
            (State::Reasoning { summary, .. }, Delta::Summary { index, text }) => {
                cx.hold(text.len())?;
                let part = index.min(summary.len());
                event["summary_index"] = part.into();
                if part == summary.len() {
                    let previous = part.checked_sub(1).map(|p| (p, summary[p].clone()));
                    summary.push(String::new());
                    if let Some((previous, text)) = previous {
                        self.summary_done(&event, previous, text, out);
                    }
                    let mut added = event.clone();
                    added["part"] = json!({"type": "summary_text", "text": ""});
                    self.send("response.reasoning_summary_part.added", added, out);
                }
                if let State::Reasoning { summary, .. } = &mut self.open[n].1.state {
                    summary[part].push_str(&text);
                }
                event["delta"] = text.into();
                "response.reasoning_summary_text.delta"
            }
            _ => return Err(error("stream", "delta does not match its item")),
        };
        self.send(name, event, out);
        Ok(())
    }

    /// Whether the part has been written in full.
    fn ended(&self, at: &PartIndex) -> bool {
        let open = self.open.iter().find(|(item, _)| *item == at.item.item);
        match open.map(|(_, open)| &open.state) {
            Some(State::Message(open)) => open.as_ref().is_none_or(|part| part.part != at.part),
            Some(_) => false,
            None => true,
        }
    }

    /// Announce a citation after its part. The items that follow repeat it.
    fn late(
        &mut self,
        at: &PartIndex,
        citation: &Citation,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let unknown = || error("stream", "a citation of an unknown part");
        let open = self.open.iter_mut().find(|(item, _)| *item == at.item.item);
        let (index, item) = match open {
            Some((_, open)) => (open.index, &mut open.item),
            None => {
                let message = self.messages.iter().find(|(item, _)| *item == at.item.item);
                let (_, index) = *message.ok_or_else(unknown)?;
                (index, &mut self.output[index])
            }
        };
        let id = item["id"].clone();
        let part = item["content"].get_mut(at.part).ok_or_else(unknown)?;
        let Some(text) = part["text"].as_str() else {
            return Err(unknown());
        };
        let Some(native) = annotation(citation, text, &mut cx.report) else {
            return Ok(());
        };
        let Some(annotations) = part["annotations"].as_array_mut() else {
            return Err(unknown());
        };
        annotations.push(native.clone());
        let event = json!({
            "item_id": id, "output_index": index, "content_index": at.part,
            "annotation_index": annotations.len() - 1, "annotation": native,
        });
        self.send("response.output_text.annotation.added", event, out);
        Ok(())
    }

    fn summary_done(&mut self, base: &Value, index: usize, text: String, out: &mut Vec<u8>) {
        let mut event = base.clone();
        event["summary_index"] = index.into();
        event["text"] = text.clone().into();
        self.send("response.reasoning_summary_text.done", event, out);
        let mut event = base.clone();
        event["summary_index"] = index.into();
        event["part"] = json!({"type": "summary_text", "text": text});
        self.send("response.reasoning_summary_part.done", event, out);
    }

    fn part_started(&mut self, at: &PartIndex, part: &Part, out: &mut Vec<u8>) -> Result<()> {
        let n = self.find(&at.item)?;
        let open = &mut self.open[n].1;
        let refusal = matches!(part.body, Content::Refusal(_));
        open.state = State::Message(Some(Text {
            part: at.part,
            refusal,
            text: String::new(),
            logprobs: Vec::new(),
            citations: Vec::new(),
        }));
        let part = match refusal {
            true => json!({"type": "refusal", "refusal": ""}),
            false => {
                json!({"type": "output_text", "text": "", "annotations": [], "logprobs": []})
            }
        };
        let event = json!({
            "item_id": open.item["id"], "output_index": open.index,
            "content_index": at.part, "part": part,
        });
        self.send("response.content_part.added", event, out);
        Ok(())
    }

    fn part_done(
        &mut self,
        at: &PartIndex,
        snapshot: Option<Box<Part>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let n = self.find(&at.item)?;
        let open = &mut self.open[n].1;
        let State::Message(part) = &mut open.state else {
            return Err(error("stream", "part outside a message"));
        };
        let Some(mut part) = part.take() else {
            return Err(error("stream", "part ended twice"));
        };
        if let Some(mut snapshot) = snapshot {
            part.citations.append(&mut snapshot.citations);
            if let Some(signature) = snapshot.signature {
                open.signatures.push((at.part, signature));
            }
        }
        let base = json!({
            "item_id": open.item["id"], "output_index": open.index, "content_index": at.part,
        });
        let native = if part.refusal {
            json!({"type": "refusal", "refusal": part.text})
        } else {
            let annotations = part.citations.iter();
            let annotations: Vec<_> = annotations
                .filter_map(|citation| annotation(citation, &part.text, &mut cx.report))
                .collect();
            json!({
                "type": "output_text", "text": part.text,
                "annotations": annotations, "logprobs": part.logprobs,
            })
        };
        if let Some(content) = self.open[n].1.item["content"].as_array_mut() {
            content.push(native.clone());
        }
        let with = |fields: Value| {
            let mut event = base.clone();
            if let (Some(event), Value::Object(fields)) = (event.as_object_mut(), fields) {
                event.extend(fields);
            }
            event
        };
        for (index, annotation) in native["annotations"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let event = with(json!({"annotation_index": index, "annotation": annotation}));
            self.send("response.output_text.annotation.added", event, out);
        }
        if part.refusal {
            let event = with(json!({"refusal": native["refusal"]}));
            self.send("response.refusal.done", event, out);
        } else {
            let event = with(json!({"text": native["text"], "logprobs": native["logprobs"]}));
            self.send("response.output_text.done", event, out);
        }
        self.send(
            "response.content_part.done",
            with(json!({"part": native})),
            out,
        );
        Ok(())
    }

    fn done(
        &mut self,
        at: &ItemIndex,
        snapshot: Option<Box<Item>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let Some(n) = self.open.iter().position(|(item, _)| *item == at.item) else {
            let Some(item) = snapshot else {
                return Ok(());
            };
            for item in cx.encode_pieces(*item)? {
                cx.hold(item.to_string().len())?;
                let mut added = item.clone();
                if added.get("status").is_some() {
                    added["status"] = "in_progress".into();
                }
                let index = self.add(added, out);
                self.finish(index, item, out);
            }
            return Ok(());
        };
        let (_, open) = self.open.swap_remove(n);
        let Open {
            index,
            mut item,
            state,
            signatures,
        } = open;
        let base = json!({"item_id": item["id"], "output_index": index});
        match state {
            State::Message(_) => {
                self.messages.push((at.item, index));
                item["status"] = "completed".into();
                if !signatures.is_empty()
                    && let Some(id) = item["id"].as_str()
                {
                    let mut parts: Vec<_> = item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|part| {
                            track::part(Content::Text(
                                part["text"].as_str().unwrap_or_default().to_owned(),
                            ))
                        })
                        .collect();
                    for (n, sig) in signatures {
                        if let Some(part) = parts.get_mut(n) {
                            part.signature = Some(sig)
                        }
                    }
                    let message = track::message(None, None, parts);
                    let kept = response::keep(&message, id, &cx.options.replay)?;
                    unkept(kept, cx);
                }
            }
            State::Reasoning { text, summary } => {
                for (part, text) in text.iter().enumerate() {
                    let mut event = base.clone();
                    event["content_index"] = part.into();
                    event["text"] = text.as_str().into();
                    self.send("response.reasoning_text.done", event, out);
                }
                if let Some(last) = summary.last() {
                    self.summary_done(&base, summary.len() - 1, last.clone(), out);
                }
                let list = |kind: &str, all: Vec<String>| -> Value {
                    all.into_iter()
                        .map(|text| json!({"type": kind, "text": text}))
                        .collect()
                };
                item["summary"] = list("summary_text", summary);
                if !text.is_empty() {
                    item["content"] = list("reasoning_text", text);
                }
                if let Some(mut seal) = snapshot
                    && let Some(id) = item["id"].as_str()
                {
                    if let ItemBody::Reasoning(t) = &mut seal.body {
                        t.text = item["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|p| p["text"].as_str().map(str::to_owned))
                            .collect();
                    }
                    let kept = response::keep(&seal, id, &cx.options.replay)?;
                    let native = match &seal.body {
                        ItemBody::Reasoning(t) => {
                            response::items::unseal(&t.encrypted, Dialect::OpenAiResponses)
                        }
                        _ => None,
                    };
                    unkept(kept || native.is_some(), cx);
                    if let Some(native) = native {
                        item["encrypted_content"] = native.into();
                    }
                }
            }
            State::Tool {
                input,
                custom,
                signature,
            } => {
                let field = if custom { "input" } else { "arguments" };
                let late = match snapshot.map(|item| item.body) {
                    Some(ItemBody::ToolCall(call)) => call.signature,
                    _ => None,
                };
                let input = String::from_utf8(input)
                    .map_err(|_| error("arguments", "tool input is not UTF-8"))?;
                let mut event = base;
                event[field] = input.as_str().into();
                let truncated =
                    !custom && serde_json::from_str::<serde::de::IgnoredAny>(&input).is_err();
                if let Some(signature) = late.or(signature)
                    && let Some(id) = item["id"].as_str()
                {
                    let text = |name: &str| item[name].as_str().map(str::to_owned);
                    let mut call = track::reasoning(None);
                    call.body = ItemBody::ToolCall(ToolCall {
                        call_id: text("call_id"),
                        tool: ToolName {
                            namespace: text("namespace"),
                            name: text("name").unwrap_or_default(),
                        },
                        execution: Execution::Client,
                        input: match custom {
                            true => ToolInput::Text(input.clone()),
                            false => ToolInput::Arguments(input.clone().into()),
                        },
                        signature: Some(signature),
                    });
                    let kept = response::keep(&call, id, &cx.options.replay)?;
                    unkept(kept, cx);
                }
                item[field] = input.into();
                item["status"] = if truncated { "incomplete" } else { "completed" }.into();
                if custom {
                    self.send("response.custom_tool_call_input.done", event, out);
                } else {
                    event["name"] = item["name"].clone();
                    self.send("response.function_call_arguments.done", event, out);
                }
            }
        }
        self.finish(index, item, out);
        Ok(())
    }

    fn complete(
        &mut self,
        snapshot: Option<Box<Output>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let output = self.tail.complete(snapshot);
        if output.candidates.len() > 1 {
            return Err(error("candidates", "Responses has a single output"));
        }
        let mut body = cx.encode(output)?;
        body["created_at"] = self.created.into();
        body["output"] = std::mem::take(&mut self.output).into();
        let name = match body["status"].as_str() {
            Some("incomplete") => "response.incomplete",
            Some("failed") => "response.failed",
            _ => "response.completed",
        };
        self.last(name, body, cx, out);
        Ok(())
    }
}

fn unkept(kept: bool, cx: &Context) {
    if !kept {
        cx.report.loss("signature", response::UNKEPT);
    }
}

impl Encode for Encoder {
    fn event(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::Started { .. } => self.started(cx, out)?,
            EventBody::Status(_) => out.extend_from_slice(b": keepalive\n\n"),
            EventBody::ItemStarted { at, .. } | EventBody::ItemDone { at, .. }
                if at.candidate != 0 =>
            {
                return Err(error("candidates", "Responses has a single output"));
            }
            EventBody::ItemStarted { at, item } => self.start(at, *item, cx, out)?,
            EventBody::PartStarted { at, part } => self.part_started(&at, &part, out)?,
            EventBody::Delta {
                at,
                delta: Delta::Citation(citation),
            } if self.ended(&at) => self.late(&at, &citation, cx, out)?,
            EventBody::Delta { at, delta } => self.delta(&at, delta, cx, out)?,
            EventBody::ToolDelta { at, delta, .. } => {
                let n = self.find(&at)?;
                let open = &mut self.open[n].1;
                let State::Tool { input, custom, .. } = &mut open.state else {
                    return Err(error("stream", "tool input outside a call"));
                };
                let delta = match delta {
                    ToolDelta::Text(text) if *custom => Bytes::from(text),
                    ToolDelta::Arguments(json) if !*custom => json,
                    _ => return Err(error("stream", "delta does not match its tool call")),
                };
                cx.hold(delta.len())?;
                input.extend_from_slice(&delta);
                let name = match custom {
                    true => "response.custom_tool_call_input.delta",
                    false => "response.function_call_arguments.delta",
                };
                let event = json!({
                    "item_id": open.item["id"], "output_index": open.index,
                    "delta": String::from_utf8_lossy(&delta),
                });
                self.send(name, event, out);
            }
            EventBody::PartDone { at, snapshot } => self.part_done(&at, snapshot, cx, out)?,
            EventBody::ItemDone { at, snapshot } => self.done(&at, snapshot, cx, out)?,
            EventBody::CandidateDone { candidate, finish } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => self.complete(snapshot, cx, out)?,
            EventBody::Failed(failure) => self.fail(&failure, cx, out),
        }
        Ok(())
    }

    fn fail(&mut self, failure: &GenerationError, cx: &mut Context, out: &mut Vec<u8>) {
        let code = match classify(failure) {
            Class::RateLimit => "rate_limit_exceeded",
            Class::Overflow => overflow::CODE,
            Class::Invalid => "invalid_prompt",
            Class::Overloaded | Class::Other => "server_error",
        };
        let mut response = std::mem::take(&mut self.response);
        if response.is_null() {
            response = json!({
                "id": cx.options.response_id, "object": "response",
                "created_at": self.created, "model": cx.options.model,
                "incomplete_details": null, "instructions": null, "metadata": null,
                "parallel_tool_calls": true, "temperature": null, "tool_choice": "auto",
                "tools": [], "top_p": null, "usage": null,
            });
        }
        response["status"] = "failed".into();
        response["error"] = json!({"code": code, "message": failure.message});
        // Unfinished items are left out. The client already saw that they never ended.
        let output = std::mem::take(&mut self.output);
        response["output"] = output.into_iter().filter(|item| !item.is_null()).collect();
        self.last("response.failed", response, cx, out);
    }
}
