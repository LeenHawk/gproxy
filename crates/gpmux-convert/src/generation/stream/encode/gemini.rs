//! Gemini function calls are whole parts. Items of one candidate are written in order.
use super::{Builder, Class, Encode, Order, Tail, Visible, classify, sse, track};
use crate::generation::stream::{
    error,
    native::{Context, Result},
};
use gpmux_ir::generation::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Encoder {
    array_started: bool,
    order: Order,
    ready: Vec<EventBody>,
    /// Candidates progress independently.
    items: Vec<(usize, Current)>,
    tail: Tail,
}

enum Current {
    Message { text: String },
    Reasoning(Visible),
    Whole(Box<Builder>),
}

impl Encoder {
    fn current(&mut self, candidate: usize) -> Option<&mut Current> {
        self.items
            .iter_mut()
            .find(|(c, _)| *c == candidate)
            .map(|(_, item)| item)
    }

    fn record(&mut self, cx: &Context, body: &Value, last: bool, out: &mut Vec<u8>) {
        if !cx.options.array {
            sse(None, body, out);
            return;
        }
        out.push(if self.array_started { b',' } else { b'[' });
        self.array_started = true;
        let _ = serde_json::to_writer(&mut *out, body);
        if last {
            out.push(b']');
        }
    }

    /// `candidate` holds the fields that belong next to the index.
    fn send(&mut self, index: usize, mut candidate: Value, cx: &Context, out: &mut Vec<u8>) {
        candidate["index"] = index.into();
        let chunk = json!({
            "candidates": [candidate], "modelVersion": cx.options.model,
            "responseId": cx.options.response_id,
        });
        self.record(cx, &chunk, false, out);
    }

    fn parts(&mut self, index: usize, parts: Value, cx: &Context, out: &mut Vec<u8>) {
        let content = json!({"role": "model", "parts": parts});
        self.send(index, json!({"content": content}), cx, out);
    }

    fn text(
        &mut self,
        at: &PartIndex,
        text: String,
        logprobs: Vec<Logprob>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        cx.hold(text.len())?;
        let index = at.item.candidate;
        if let Some(Current::Message { text: all }) = self.current(index) {
            all.push_str(&text);
        }
        let mut candidate = json!({"content": {"role": "model", "parts": [{"text": text}]}});
        if !logprobs.is_empty() {
            let mut body = cx.encode(Output {
                candidates: vec![Candidate {
                    index: 0,
                    items: Vec::new(),
                    finish: Some(Finish::EndTurn),
                    continuation_token: None,
                    logprobs,
                    grounding: Vec::new(),
                    safety: Vec::new(),
                }],
                ..Output::default()
            })?;
            let result = body["candidates"][0]["logprobsResult"].take();
            if !result.is_null() {
                candidate["logprobsResult"] = result;
            }
        }
        self.send(index, candidate, cx, out);
        Ok(())
    }

    /// Citations are candidate metadata. Encoding them needs the text they refer to.
    fn cite(
        &mut self,
        index: usize,
        citations: Vec<Citation>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if citations.is_empty() {
            return Ok(());
        }
        let text = match self.current(index) {
            Some(Current::Message { text }) => text.clone(),
            _ => return Ok(()),
        };
        let mut part = track::part(Content::Text(text));
        part.citations = citations;
        let native = cx.encode_items(vec![track::message(None, None, vec![part])])?;
        let mut candidate = json!({"content": {"role": "model", "parts": [{"text": ""}]}});
        let mut found = false;
        for field in ["groundingMetadata", "citationMetadata"] {
            if let Some(value) = native.get(field).filter(|v| !v.is_null()) {
                candidate[field] = value.clone();
                found = true;
            }
        }
        if found {
            self.send(index, candidate, cx, out);
        }
        Ok(())
    }

    fn write(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::ItemStarted { at, item } => {
                let item = match &item.body {
                    ItemBody::Message(_) => Current::Message {
                        text: String::new(),
                    },
                    ItemBody::Reasoning(_) => Current::Reasoning(Visible::default()),
                    _ => Current::Whole(Box::new(Builder::new(*item))),
                };
                self.items.push((at.candidate, item));
            }
            EventBody::Delta { at, delta } => {
                let index = at.item.candidate;
                match (self.current(index), delta) {
                    (Some(Current::Whole(builder)), delta) => builder.delta(at.part, delta, cx)?,
                    (Some(Current::Reasoning(visible)), delta) => {
                        if let Some(text) = visible.text(delta, cx) {
                            self.parts(index, json!([{"text": text, "thought": true}]), cx, out);
                        }
                    }
                    (_, Delta::Text { text, logprobs }) => {
                        self.text(&at, text, logprobs, cx, out)?;
                    }
                    (_, Delta::Refusal(text)) => self.text(&at, text, Vec::new(), cx, out)?,
                    (_, Delta::Citation(citation)) => self.cite(index, vec![citation], cx, out)?,
                    _ => cx
                        .report
                        .loss("delta", "content without a Gemini equivalent"),
                }
            }
            EventBody::ToolDelta { at, delta, .. } => match self.current(at.candidate) {
                Some(Current::Whole(builder)) => builder.tool_delta(delta, cx)?,
                _ => return Err(error("stream", "tool input outside a call")),
            },
            EventBody::PartDone { at, snapshot } => {
                let index = at.item.candidate;
                if let Some(part) = snapshot {
                    self.cite(index, part.citations, cx, out)?;
                }
                if let Some(Current::Message { text }) = self.current(index) {
                    text.clear();
                }
            }
            EventBody::ItemDone { at, snapshot } => {
                let index = at.candidate;
                let open = self.items.iter().position(|(c, _)| *c == index);
                let item = match open.map(|n| self.items.swap_remove(n).1) {
                    Some(Current::Whole(builder)) => Some(builder.finish(snapshot)),
                    // What is left of a streamed item is at most its signature.
                    _ => snapshot.map(|item| *item),
                };
                if let Some(item) = item {
                    let parts = cx.encode_pieces(item)?;
                    if !parts.is_empty() {
                        self.parts(index, parts.into(), cx, out);
                    }
                }
            }
            EventBody::CandidateDone { candidate, finish } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => {
                let output = self.tail.complete(snapshot);
                let mut body = cx.encode(output)?;
                if let Some(candidates) = body["candidates"].as_array_mut() {
                    for candidate in candidates {
                        // Clients read the content of every candidate they receive.
                        let parts = &candidate["content"]["parts"];
                        if parts.as_array().is_none_or(Vec::is_empty) {
                            candidate["content"] =
                                json!({"role": "model", "parts": [{"text": ""}]});
                        }
                    }
                }
                self.record(cx, &body, true, out);
            }
            EventBody::Started { .. }
            | EventBody::Status(_)
            | EventBody::PartStarted { .. }
            | EventBody::Failed(_) => {}
        }
        Ok(())
    }
}

impl Encode for Encoder {
    fn event(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        if let EventBody::Failed(failure) = &event {
            self.fail(failure, cx, out);
            return Ok(());
        }
        let mut ready = std::mem::take(&mut self.ready);
        self.order.push(event, &mut ready, cx)?;
        for event in ready.drain(..) {
            self.write(event, cx, out)?;
        }
        self.ready = ready;
        Ok(())
    }

    fn fail(&mut self, failure: &GenerationError, cx: &mut Context, out: &mut Vec<u8>) {
        let (code, status) = match classify(failure) {
            Class::RateLimit => (429, "RESOURCE_EXHAUSTED"),
            Class::Overloaded => (503, "UNAVAILABLE"),
            Class::Invalid => (400, "INVALID_ARGUMENT"),
            Class::Other => (500, "INTERNAL"),
        };
        let error = json!({"code": code, "message": failure.message, "status": status});
        self.record(cx, &json!({"error": error}), true, out);
    }
}
