//! Claude content blocks never overlap, so parallel items are written in turn.
use super::{
    Builder, Class, Encode, Order, Tail, Visible, classify, overflow, sse, text_input, track,
};
use crate::generation::{
    response::{
        cite::{Listing, SOURCES},
        claude_citation, claude_unverified as unverified,
    },
    stream::{
        error,
        native::{Context, Result},
    },
};
use gyrcora_ir::generation::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Encoder {
    /// `message_start` was sent. Nothing may precede it.
    started: bool,
    order: Order,
    ready: Vec<EventBody>,
    /// The index of the next block, or of the open one.
    index: usize,
    /// A block was started and has not stopped.
    open: bool,
    /// The IR item of `item`, and the part whose text is in the open block.
    at: usize,
    part: Option<usize>,
    item: Current,
    /// Sources Claude's citations cannot carry. They wait for the end of the answer.
    sources: Listing,
    /// The turn ends with tool calls, and no text can follow them.
    called: bool,
    tail: Tail,
}

#[derive(Default)]
enum Current {
    #[default]
    None,
    Message,
    Reasoning(Visible),
    Tool,
    Whole(Box<Builder>),
}

fn send(event: Value, out: &mut Vec<u8>) {
    sse(event["type"].as_str(), &event, out);
}

impl Encoder {
    /// Blocks start with their first content, so empty ones are never written.
    fn start(&mut self, block: Value, out: &mut Vec<u8>) {
        if !self.open {
            self.open = true;
            let index = self.index;
            send(
                json!({"type": "content_block_start", "index": index, "content_block": block}),
                out,
            );
        }
    }

    fn delta(&mut self, delta: Value, out: &mut Vec<u8>) {
        let index = self.index;
        send(
            json!({"type": "content_block_delta", "index": index, "delta": delta}),
            out,
        );
    }

    fn stop(&mut self, out: &mut Vec<u8>) {
        self.part = None;
        if std::mem::take(&mut self.open) {
            send(
                json!({"type": "content_block_stop", "index": self.index}),
                out,
            );
            self.index += 1;
        }
    }

    fn text(&mut self, text: String, out: &mut Vec<u8>) {
        self.start(json!({"type": "text", "text": ""}), out);
        self.delta(json!({"type": "text_delta", "text": text}), out);
    }

    fn thinking(&mut self, text: String, out: &mut Vec<u8>) {
        self.start(
            json!({"type": "thinking", "thinking": "", "signature": ""}),
            out,
        );
        self.delta(json!({"type": "thinking_delta", "thinking": text}), out);
    }

    /// Write a complete block. Kinds that normally stream must still use deltas,
    /// because clients ignore their content in the start event.
    fn block(&mut self, mut block: Value, out: &mut Vec<u8>) {
        let take = |block: &mut Value, field: &str| match block[field].take() {
            Value::String(text) => text,
            _ => String::new(),
        };
        match block["type"].as_str() {
            Some("text") => {
                let text = take(&mut block, "text");
                if text.is_empty() {
                    return;
                }
                self.text(text, out);
                self.citations(&mut block, out);
            }
            Some("thinking") => {
                let text = take(&mut block, "thinking");
                let signature = take(&mut block, "signature");
                self.thinking(text, out);
                if !signature.is_empty() {
                    self.delta(
                        json!({"type": "signature_delta", "signature": signature}),
                        out,
                    );
                }
            }
            Some(kind @ ("tool_use" | "server_tool_use" | "mcp_tool_use")) => {
                if kind == "tool_use" {
                    self.list(out);
                    self.called = true;
                }
                let input = std::mem::replace(&mut block["input"], json!({}));
                self.start(block, out);
                let json = input.to_string();
                self.delta(
                    json!({"type": "input_json_delta", "partial_json": json}),
                    out,
                );
            }
            _ => self.start(block, out),
        }
        self.stop(out);
    }

    fn citations(&mut self, block: &mut Value, out: &mut Vec<u8>) {
        if let Value::Array(citations) = block["citations"].take() {
            for citation in citations {
                self.delta(
                    json!({"type": "citations_delta", "citation": citation}),
                    out,
                );
            }
        }
    }

    fn write(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::ItemStarted { at, item } => {
                self.at = at.item;
                self.item = match &item.body {
                    ItemBody::Message(_) => Current::Message,
                    ItemBody::Reasoning(_) => Current::Reasoning(Visible::default()),
                    ItemBody::ToolCall(call) if !text_input(&item.body) => {
                        let head = track::tool_head(&item, call);
                        let block = cx.encode_pieces(head)?.into_iter().next();
                        let mut block =
                            block.ok_or_else(|| error("content", "tool call was not encoded"))?;
                        block["input"] = json!({});
                        self.list(out);
                        self.called = true;
                        self.start(block, out);
                        Current::Tool
                    }
                    _ => Current::Whole(Box::new(Builder::new(*item))),
                };
            }
            EventBody::Delta { at, delta } => match (&mut self.item, delta) {
                // They can also belong to an item that has ended.
                (_, Delta::Citation(citation)) => self.cite(&at, vec![citation], cx, out),
                (Current::Whole(builder), delta) => builder.delta(at.part, delta, cx)?,
                (Current::Reasoning(visible), delta) => {
                    if let Some(text) = visible.text(delta, cx) {
                        self.thinking(text, out);
                    }
                }
                (_, Delta::Text { text, logprobs }) => {
                    if !logprobs.is_empty() {
                        cx.report
                            .loss("logprobs", "Claude does not report probabilities");
                    }
                    if !text.is_empty() {
                        self.text(text, out);
                        self.part = Some(at.part);
                    }
                }
                (_, Delta::Refusal(text)) => self.text(text, out),
                _ => cx
                    .report
                    .loss("delta", "content without a Claude equivalent"),
            },
            EventBody::ToolDelta { delta, .. } => match (&mut self.item, delta) {
                (Current::Whole(builder), delta) => builder.tool_delta(delta, cx)?,
                (_, ToolDelta::Arguments(json)) => {
                    let json = String::from_utf8_lossy(&json);
                    self.delta(
                        json!({"type": "input_json_delta", "partial_json": json}),
                        out,
                    );
                }
                _ => return Err(error("stream", "delta does not match its tool call")),
            },
            EventBody::PartDone { at, snapshot } => {
                if let Some(part) = snapshot {
                    if part.signature.is_some() {
                        cx.report.loss("signature", "Claude does not sign text");
                    }
                    self.cite(&at, part.citations, cx, out);
                }
                self.stop(out);
            }
            EventBody::ItemDone { snapshot, .. } => {
                let item = match std::mem::take(&mut self.item) {
                    Current::Whole(builder) => Some(builder.finish(snapshot)),
                    Current::None => snapshot.map(|item| *item),
                    Current::Reasoning(_) => {
                        for mut block in match snapshot {
                            Some(seal) => cx.encode_pieces(*seal)?,
                            None => Vec::new(),
                        } {
                            if block["type"] != "thinking" || !self.open {
                                self.stop(out);
                                self.block(block, out);
                                continue;
                            }
                            // The signature belongs to the block that holds the text.
                            let signature = block["signature"].take();
                            if signature.as_str().is_some_and(|s| !s.is_empty()) {
                                let delta =
                                    json!({"type": "signature_delta", "signature": signature});
                                self.delta(delta, out);
                            }
                        }
                        None
                    }
                    Current::Tool => {
                        if matches!(
                            snapshot.map(|item| item.body),
                            Some(ItemBody::ToolCall(ToolCall {
                                signature: Some(_),
                                ..
                            }))
                        ) {
                            cx.report
                                .loss("signature", "Claude does not sign tool calls");
                        }
                        None
                    }
                    Current::Message => None,
                };
                self.stop(out);
                if let Some(item) = item {
                    for block in cx.encode_pieces(item)? {
                        self.block(block, out);
                    }
                }
            }
            EventBody::CandidateDone { candidate, finish } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => self.complete(snapshot, cx, out)?,
            EventBody::Started { .. }
            | EventBody::Status(_)
            | EventBody::PartStarted { .. }
            | EventBody::Failed(_) => {}
        }
        Ok(())
    }

    fn cite(
        &mut self,
        at: &PartIndex,
        citations: Vec<Citation>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) {
        let open = self.open && self.at == at.item.item && self.part == Some(at.part);
        for citation in citations {
            let native = claude_citation(&citation, &mut cx.report);
            match native.filter(|_| open) {
                Some(native) => {
                    let delta = json!({"type": "citations_delta", "citation": native});
                    self.delta(delta, out);
                }
                None => self.unverified(&citation, cx),
            }
        }
    }

    fn unverified(&mut self, citation: &Citation, cx: &mut Context) {
        let listed = !cx.options.structured;
        unverified(listed, &mut cx.report);
        if listed {
            self.sources.cite(citation);
        }
    }

    /// Write the waiting sources as a block of their own.
    fn list(&mut self, out: &mut Vec<u8>) {
        if let Some(text) = self.sources.take(SOURCES) {
            self.stop(out);
            self.text(text, out);
            self.stop(out);
        }
    }

    fn complete(
        &mut self,
        snapshot: Option<Box<Output>>,
        cx: &mut Context,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let mut output = self.tail.complete(snapshot);
        if output.candidates.len() > 1 {
            return Err(error("candidates", "Claude has a single answer"));
        }
        for candidate in &mut output.candidates {
            for citation in std::mem::take(&mut candidate.grounding) {
                self.unverified(&citation, cx);
            }
        }
        if !self.called {
            self.list(out);
        } else if self.sources.take(SOURCES).is_some() {
            let reason = "the sources came after the tool calls, which end the turn";
            cx.report.loss("citations", reason);
        }
        let mut body = cx.encode(output)?;
        let mut delta = json!({
            "stop_reason": body["stop_reason"].take(),
            "stop_sequence": body["stop_sequence"].take(),
        });
        if let Some(details) = body.get_mut("stop_details").filter(|d| !d.is_null()) {
            delta["stop_details"] = details.take();
        }
        let usage = body["usage"].take();
        send(
            json!({"type": "message_delta", "delta": delta, "usage": usage}),
            out,
        );
        send(json!({"type": "message_stop"}), out);
        Ok(())
    }
}

impl Encode for Encoder {
    fn event(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::Started { .. } => {
                self.started = true;
                let reason = "input counts are only known at the end and start at zero";
                cx.report.loss("message_start.usage", reason);
                let message = json!({
                    "id": cx.options.response_id, "type": "message", "role": "assistant",
                    "model": cx.options.model, "content": [],
                    "stop_reason": null, "stop_sequence": null,
                    "usage": {"input_tokens": 0, "output_tokens": 0},
                });
                send(json!({"type": "message_start", "message": message}), out);
            }
            EventBody::Status(_) if !self.started => {}
            EventBody::Status(_) => send(json!({"type": "ping"}), out),
            EventBody::Failed(failure) => self.fail(&failure, cx, out),
            EventBody::ItemStarted { at, .. } | EventBody::ItemDone { at, .. }
                if at.candidate != 0 =>
            {
                return Err(error("candidates", "Claude has a single answer"));
            }
            event => {
                let mut ready = std::mem::take(&mut self.ready);
                self.order.push(event, &mut ready, cx)?;
                for event in ready.drain(..) {
                    self.write(event, cx, out)?;
                }
                self.ready = ready;
            }
        }
        Ok(())
    }

    fn fail(&mut self, failure: &GenerationError, _: &mut Context, out: &mut Vec<u8>) {
        let kind = match classify(failure) {
            Class::RateLimit => "rate_limit_error",
            Class::Overloaded => "overloaded_error",
            Class::Overflow | Class::Invalid => "invalid_request_error",
            Class::Other => "api_error",
        };
        let message = match classify(failure) {
            Class::Overflow => overflow::claude(&failure.message),
            _ => failure.message.clone(),
        };
        let error = json!({"type": kind, "message": message});
        send(json!({"type": "error", "error": error}), out);
    }
}
