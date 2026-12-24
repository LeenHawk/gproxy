//! Chat keeps text, reasoning and tool calls in separate fields of one message.
use super::{Builder, Class, Encode, Tail, Visible, classify, seconds, sse, text_input, track};
use crate::generation::stream::native::{Context, Result};
use gpmux_ir::generation::*;
use serde_json::{Map, Value, json};

pub struct Encoder {
    created: u64,
    candidates: Vec<Candidate>,
    tail: Tail,
}

struct Candidate {
    index: usize,
    started: bool,
    /// Tool calls are numbered on their own, not by item.
    tools: usize,
    details: usize,
    items: Vec<(usize, Open)>,
}

/// A text delta and its eventual signature belong to one reasoning detail.
/// A stable ID also lets clients replay an unmerged list of fragments.
struct Detail {
    id: String,
    index: usize,
    format: &'static str,
}

impl Candidate {
    fn number_details(&mut self, mut values: Value, identity: Option<&Detail>) -> Value {
        if let Some(list) = values.as_array_mut() {
            for detail in list {
                if let Some(info) = identity {
                    detail["id"] = info.id.as_str().into();
                    detail["index"] = info.index.into();
                } else {
                    detail["index"] = self.details.into();
                    self.details += 1;
                }
            }
        }
        values
    }
}

enum Open {
    Message,
    Reasoning(Visible, Option<Detail>),
    Tool { index: usize, custom: bool },
    Whole(Box<Builder>),
}

impl Encoder {
    pub fn new() -> Self {
        Self {
            created: seconds(),
            candidates: Vec::new(),
            tail: Tail::default(),
        }
    }

    fn candidate(&mut self, index: usize) -> &mut Candidate {
        let at = self.candidates.iter().position(|c| c.index == index);
        let at = at.unwrap_or_else(|| {
            self.candidates.push(Candidate {
                index,
                started: false,
                tools: 0,
                details: 0,
                items: Vec::new(),
            });
            self.candidates.len() - 1
        });
        &mut self.candidates[at]
    }

    fn open(&mut self, at: &ItemIndex) -> Option<&mut Open> {
        let items = &mut self.candidate(at.candidate).items;
        items
            .iter_mut()
            .find(|(i, _)| *i == at.item)
            .map(|(_, open)| open)
    }

    fn chunk(&self, choices: Value, cx: &Context) -> Value {
        let mut chunk = json!({
            "id": cx.options.response_id, "object": "chat.completion.chunk",
            "created": self.created, "model": cx.options.model, "choices": choices,
        });
        if cx.options.include_usage {
            chunk["usage"] = Value::Null;
        }
        chunk
    }

    fn send(&mut self, candidate: usize, mut choice: Value, cx: &Context, out: &mut Vec<u8>) {
        choice["index"] = candidate.into();
        let state = self.candidate(candidate);
        if !state.started {
            state.started = true;
            choice["delta"]["role"] = "assistant".into();
        }
        if choice.get("finish_reason").is_none() {
            choice["finish_reason"] = Value::Null;
        }
        sse(None, &self.chunk(json!([choice]), cx), out);
    }

    fn delta(&mut self, candidate: usize, delta: Value, cx: &Context, out: &mut Vec<u8>) {
        self.send(candidate, json!({"delta": delta}), cx, out);
    }

    /// Send a complete message object as one delta.
    fn whole(&mut self, candidate: usize, message: Value, cx: &Context, out: &mut Vec<u8>) {
        let Value::Object(message) = message else {
            return;
        };
        let mut delta = Map::new();
        for (name, mut value) in message {
            if name == "role" || is_empty(&value) {
                continue;
            }
            if name == "tool_calls"
                && let Value::Array(calls) = &mut value
            {
                for call in calls {
                    let state = self.candidate(candidate);
                    call["index"] = state.tools.into();
                    state.tools += 1;
                }
            }
            if name == "reasoning_details" {
                value = self.candidate(candidate).number_details(value, None);
            }
            delta.insert(name, value);
        }
        if !delta.is_empty() {
            self.delta(candidate, Value::Object(delta), cx, out);
        }
    }

    fn citations(
        &mut self,
        candidate: usize,
        citations: Vec<Citation>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if citations.is_empty() {
            return Ok(());
        }
        let mut part = track::part(Content::Text(String::new()));
        part.citations = citations;
        let mut message = cx.encode_items(vec![track::message(None, None, vec![part])])?;
        let annotations = message["annotations"].take();
        if !is_empty(&annotations) {
            self.delta(candidate, json!({"annotations": annotations}), cx, out);
        }
        Ok(())
    }

    fn start(
        &mut self,
        at: ItemIndex,
        item: Item,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let open = match &item.body {
            ItemBody::Message(_) => Open::Message,
            ItemBody::Reasoning(_) => {
                let format = match cx.upstream {
                    gpmux_protocol::Dialect::Claude => Some("anthropic-claude-v1"),
                    gpmux_protocol::Dialect::Gemini => Some("google-gemini-v1"),
                    _ => None,
                };
                let detail = format.map(|format| {
                    let state = self.candidate(at.candidate);
                    let index = state.details;
                    state.details += 1;
                    Detail {
                        id: item.id.unwrap_or_else(|| crate::generation::id("rs_")),
                        index,
                        format,
                    }
                });
                Open::Reasoning(Visible::default(), detail)
            }
            ItemBody::ToolCall(call) => {
                let text = text_input(&item.body);
                let copy = track::tool_head(&item, call);
                let mut message = cx.encode_items(vec![copy])?;
                let mut call = message["tool_calls"][0].take();
                let custom = call.get("custom").is_some();
                if call.is_null() || custom != text {
                    Open::Whole(Box::new(Builder::new(item)))
                } else {
                    let state = self.candidate(at.candidate);
                    let index = state.tools;
                    state.tools += 1;
                    call["index"] = index.into();
                    match custom {
                        true => call["custom"]["input"] = "".into(),
                        false => call["function"]["arguments"] = "".into(),
                    }
                    let mut delta = json!({"tool_calls":[call]});
                    if let Some(details) = message.get_mut("reasoning_details") {
                        delta["reasoning_details"] = state.number_details(details.take(), None);
                    }
                    self.delta(at.candidate, delta, cx, out);
                    Open::Tool { index, custom }
                }
            }
            _ => Open::Whole(Box::new(Builder::new(item))),
        };
        self.candidate(at.candidate).items.push((at.item, open));
        Ok(())
    }

    fn done(
        &mut self,
        at: ItemIndex,
        snapshot: Option<Box<Item>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let items = &mut self.candidate(at.candidate).items;
        let open = items.iter().position(|(i, _)| *i == at.item);
        let item = match open.map(|n| items.swap_remove(n).1) {
            Some(Open::Whole(builder)) => builder.finish(snapshot),
            Some(Open::Reasoning(_, identity)) => {
                // Only a signature is left. Its text would repeat what was streamed.
                if let Some(seal) = snapshot {
                    let mut message = cx.encode_items(vec![*seal])?;
                    let details = self
                        .candidate(at.candidate)
                        .number_details(message["reasoning_details"].take(), identity.as_ref());
                    if !is_empty(&details) {
                        let delta = json!({"reasoning_details": details});
                        self.delta(at.candidate, delta, cx, out);
                    }
                }
                return Ok(());
            }
            Some(_) => return Ok(()),
            None => match snapshot {
                Some(item) => *item,
                None => return Ok(()),
            },
        };
        let message = cx.encode_items(vec![item])?;
        self.whole(at.candidate, message, cx, out);
        Ok(())
    }

    fn complete(
        &mut self,
        snapshot: Option<Box<Output>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let output = self.tail.complete(snapshot);
        let mut body = cx.encode(output)?;
        if let Value::Array(choices) = body["choices"].take() {
            for mut choice in choices {
                let index = choice["index"].as_u64().unwrap_or(0) as usize;
                let annotations = choice["message"]["annotations"].take();
                let delta = match is_empty(&annotations) {
                    true => json!({}),
                    false => json!({"annotations": annotations}),
                };
                let finish = choice["finish_reason"].take();
                let choice = json!({"delta": delta, "finish_reason": finish});
                self.send(index, choice, cx, out);
            }
        }
        if cx.options.include_usage {
            let mut chunk = self.chunk(json!([]), cx);
            chunk["usage"] = body["usage"].take();
            if chunk["usage"].is_null() {
                cx.report.loss("usage", "the upstream did not report usage");
            } else {
                sse(None, &chunk, out);
            }
        }
        out.extend_from_slice(b"data: [DONE]\n\n");
        Ok(())
    }
}

impl Encode for Encoder {
    fn event(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::Started { .. } | EventBody::PartStarted { .. } => {}
            EventBody::Status(_) => out.extend_from_slice(b": keepalive\n\n"),
            EventBody::ItemStarted { at, item } => self.start(at, *item, cx, out)?,
            EventBody::Delta { at, delta } => {
                let candidate = at.item.candidate;
                let delta = match (self.open(&at.item), delta) {
                    (Some(Open::Reasoning(visible, identity)), delta) => {
                        let Some(text) = visible.text(delta, cx) else {
                            return Ok(());
                        };
                        match identity {
                            Some(info) if visible.raw => {
                                json!({"reasoning_content":text,"reasoning_details":[{
                                    "type":"reasoning.text","format":info.format,"id":info.id,"index":info.index,"text":text
                                }]})
                            }
                            _ => json!({"reasoning_content":text}),
                        }
                    }
                    (_, Delta::Text { text, logprobs }) if logprobs.is_empty() => {
                        json!({"content": text})
                    }
                    (_, Delta::Text { text, logprobs }) => {
                        let logprobs: Vec<_> = logprobs.iter().map(logprob).collect();
                        let choice = json!({
                            "delta": {"content": text},
                            "logprobs": {"content": logprobs, "refusal": null},
                        });
                        self.send(candidate, choice, cx, out);
                        return Ok(());
                    }
                    (_, Delta::Refusal(text)) => json!({"refusal": text}),
                    (_, Delta::Citation(citation)) => {
                        return self.citations(candidate, vec![citation], cx, out);
                    }
                    _ => {
                        cx.report.loss("delta", "content without a Chat equivalent");
                        return Ok(());
                    }
                };
                self.delta(candidate, delta, cx, out);
            }
            EventBody::ToolDelta { at, delta, .. } => {
                let delta = match (self.open(&at), delta) {
                    (Some(Open::Whole(builder)), delta) => return builder.tool_delta(delta, cx),
                    (
                        Some(Open::Tool {
                            index,
                            custom: true,
                        }),
                        ToolDelta::Text(text),
                    ) => {
                        json!({"index": index, "custom": {"input": text}})
                    }
                    (Some(Open::Tool { index, .. }), ToolDelta::Arguments(json)) => {
                        let text = String::from_utf8_lossy(&json);
                        json!({"index": index, "function": {"arguments": text}})
                    }
                    _ => return Ok(()),
                };
                self.delta(at.candidate, json!({"tool_calls": [delta]}), cx, out);
            }
            EventBody::PartDone { at, snapshot } => {
                if let Some(part) = snapshot {
                    self.citations(at.item.candidate, part.citations, cx, out)?;
                }
            }
            EventBody::ItemDone { at, snapshot } => self.done(at, snapshot, cx, out)?,
            EventBody::CandidateDone { candidate, finish } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => self.complete(snapshot, cx, out)?,
            EventBody::Failed(failure) => self.fail(&failure, cx, out),
        }
        Ok(())
    }

    fn fail(&mut self, failure: &GenerationError, _: &mut Context, out: &mut Vec<u8>) {
        let kind = match classify(failure) {
            Class::RateLimit => "rate_limit_error",
            Class::Invalid => "invalid_request_error",
            Class::Overloaded | Class::Other => "server_error",
        };
        let error = json!({
            "message": failure.message, "type": kind,
            "code": failure.code, "param": failure.parameter,
        });
        sse(None, &json!({"error": error}), out);
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(list) => list.is_empty(),
        _ => false,
    }
}

pub(super) fn logprob(native: &Logprob) -> Value {
    let token = |t: &Token| {
        json!({
            "token": t.text, "logprob": t.logprob,
            "bytes": t.bytes.as_deref().unwrap_or(t.text.as_bytes()),
        })
    };
    let mut value = token(&native.token);
    value["top_logprobs"] = native.alternatives.iter().map(token).collect();
    value
}
