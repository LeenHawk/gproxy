//! Responses events carry explicit items. Finished items repeat their whole content,
//! which completes the deltas already delivered and must not contradict them.
use super::{
    Decode,
    track::{self, PartKind, Track},
};
use crate::generation::{
    hosted::{Pending, SEARCH},
    stream::{
        error,
        native::{Context, Result, index, parse, value},
    },
};
use bytes::Bytes;
use gyrcora_ir::generation::*;
use gyrcora_protocol::openai::responses::{
    input::OutputContent,
    response::{GenerateContentResponseBody, ResponseError, ResponseOutputItem},
    stream::{OutputContentPart, ResponseStreamError, StreamEvent, StreamLogprob},
};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Decoder {
    started: bool,
    items: Vec<Slot>,
    /// The client is expected to run at least one tool.
    tools: bool,
    /// Tool searches, whose output is an item of its own.
    hosted: Pending,
}

/// Terminal snapshots may compact the output array, so a call is identified
/// by its call ID even when its original output index is sparse.
fn identity(item: &ResponseOutputItem) -> Option<&str> {
    match item {
        ResponseOutputItem::Message(v) => v.id.as_deref(),
        ResponseOutputItem::Reasoning(v) => v.id.as_deref(),
        ResponseOutputItem::FunctionCall(v) => Some(&v.call_id),
        ResponseOutputItem::CustomToolCall(v) => Some(&v.call_id),
        _ => None,
    }
}

fn pairs(item: &Item) -> bool {
    match &item.body {
        ItemBody::ToolCall(call) => call.tool.name == SEARCH,
        ItemBody::ToolResult(_) => true,
        _ => false,
    }
}

struct Slot {
    identity: Option<String>,
    output_index: i64,
    state: State,
}

enum State {
    /// Mapped once complete.
    Whole,
    Message {
        parts: Vec<Sent>,
        open: Option<usize>,
    },
    Reasoning {
        text: Vec<String>,
        summary: Vec<String>,
    },
    Tool {
        sent: String,
        custom: bool,
    },
    /// A message keeps the number of citations delivered for each part.
    Done(Vec<usize>),
}

struct Sent {
    kind: PartKind,
    text: String,
    /// The complete part was seen, including its citations.
    finished: bool,
    /// Announced on their own. Finished parts normally repeat them.
    announced: Vec<Citation>,
    cited: usize,
}

impl Decode for Decoder {
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        use StreamEvent as E;
        match parse::<StreamEvent>(data, "response stream event")? {
            E::Created(e) => self.start(e.response, out),
            E::Queued(e) => self.start(e.response, out),
            E::InProgress(e) => self.start(e.response, out),
            E::Keepalive => out.push(EventBody::Status(Status::InProgress)),
            E::OutputItemAdded(e) => self.added(e.output_index, e.item, out, cx)?,
            E::ContentPartDone(e) => {
                let part = index(e.content_index, "content_index")?;
                self.part_done(e.output_index, part, e.part, out, cx)?;
            }
            E::OutputItemDone(e) => self.done(e.output_index, e.item, out, cx)?,
            E::OutputTextDelta(e) => {
                let part = index(e.content_index, "content_index")?;
                let logprobs = e.logprobs.into_iter().filter_map(logprob).collect();
                self.text(
                    e.output_index,
                    part,
                    PartKind::Text,
                    e.delta,
                    logprobs,
                    out,
                    cx,
                )?;
            }
            E::RefusalDelta(e) => {
                let part = index(e.content_index, "content_index")?;
                let kind = PartKind::Refusal;
                self.text(e.output_index, part, kind, e.delta, Vec::new(), out, cx)?;
            }
            E::ReasoningTextDelta(e) => {
                let part = index(e.content_index, "content_index")?;
                self.reasoning(e.output_index, part, false, e.delta, out, cx)?;
            }
            E::ReasoningSummaryTextDelta(e) => {
                let part = index(e.summary_index, "summary_index")?;
                self.reasoning(e.output_index, part, true, e.delta, out, cx)?;
            }
            E::FunctionCallArgumentsDelta(e) => {
                self.arguments(e.output_index, e.delta, false, out, cx)?;
            }
            E::CustomToolInputDelta(e) => self.arguments(e.output_index, e.delta, true, out, cx)?,
            E::Completed(e) => self.finish(e.response, out, cx)?,
            E::Incomplete(e) => self.finish(e.response, out, cx)?,
            E::Failed(e) => out.push(EventBody::Failed(match e.response.error {
                Some(failure) => failed(failure)?,
                None => GenerationError {
                    code: None,
                    message: "the upstream response failed without details".into(),
                    parameter: None,
                },
            })),
            E::Error(ResponseStreamError::Flat(e)) => {
                out.push(EventBody::Failed(GenerationError {
                    code: e.code,
                    message: e.message,
                    parameter: e.param,
                }));
            }
            E::Error(ResponseStreamError::Nested(e)) => {
                let detail = value(&e.error, "error")?;
                let field = |name: &str| detail[name].as_str().map(str::to_owned);
                out.push(EventBody::Failed(GenerationError {
                    code: field("code").or_else(|| field("type")),
                    message: field("message").unwrap_or_else(|| "upstream error".into()),
                    parameter: field("param"),
                }));
            }
            E::AudioDelta(_) | E::AudioTranscriptDelta(_) => {
                return Err(error("response.audio", "audio output cannot be converted"));
            }
            E::ImagePartial(_) => {
                cx.report
                    .loss("partial_image", "only the finished image is delivered");
            }
            E::Metadata(_) => cx
                .report
                .ignored("response.metadata", "upstream diagnostics"),
            E::Unknown => cx.report.unknown("response stream event"),
            E::OutputTextAnnotationAdded(e) => {
                let part = index(e.content_index, "content_index")?;
                let number = index(e.annotation_index, "annotation_index")?;
                self.annotation(e.output_index, part, number, e.annotation, out, cx)?;
            }
            // The finished part or item repeats all of these.
            E::ContentPartAdded(_)
            | E::OutputTextDone(_)
            | E::RefusalDone(_)
            | E::ReasoningTextDone(_)
            | E::ReasoningSummaryPartAdded(_)
            | E::ReasoningSummaryPartDone(_)
            | E::ReasoningSummaryTextDone(_)
            | E::FunctionCallArgumentsDone(_)
            | E::CustomToolInputDone(_)
            | E::CodeInterpreterCodeDelta(_)
            | E::CodeInterpreterCodeDone(_)
            | E::AudioDone(_)
            | E::AudioTranscriptDone(_)
            | E::ImageCall(_)
            | E::ImageGenerating(_)
            | E::ImageCompleted(_)
            | E::CodeInterpreterInProgress(_)
            | E::CodeInterpreterInterpreting(_)
            | E::CodeInterpreterCompleted(_)
            | E::FileSearchInProgress(_)
            | E::FileSearchSearching(_)
            | E::FileSearchCompleted(_)
            | E::WebSearchInProgress(_)
            | E::WebSearchSearching(_)
            | E::WebSearchCompleted(_)
            | E::McpArgumentsDelta(_)
            | E::McpArgumentsDone(_)
            | E::McpInProgress(_)
            | E::McpCompleted(_)
            | E::McpFailed(_)
            | E::McpListToolsInProgress(_)
            | E::McpListToolsCompleted(_)
            | E::McpListToolsFailed(_) => {}
        }
        Ok(())
    }
}

impl Decoder {
    fn start(&mut self, response: GenerateContentResponseBody, out: &mut Vec<EventBody>) {
        if !self.started {
            self.started = true;
            out.push(EventBody::Started {
                id: Some(response.id),
                model: Some(response.model),
            });
        }
    }

    fn added(
        &mut self,
        output_index: i64,
        item: ResponseOutputItem,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        if self.items.iter().any(|s| s.output_index == output_index) {
            return Err(error("output_index", "output item was added twice"));
        }
        let identity = identity(&item).map(str::to_owned);
        if identity.is_some() && self.items.iter().any(|s| s.identity == identity) {
            return Err(error("output", "duplicate item identity"));
        }
        let at = self.items.len();
        let (state, item) = match item {
            ResponseOutputItem::Message(m) => {
                let phase = match m.phase.flatten() {
                    Some(phase) => value(&phase, "phase")?.as_str().map(str::to_owned),
                    None => None,
                };
                let state = State::Message {
                    parts: Vec::new(),
                    open: None,
                };
                (state, track::message(m.id, phase, Vec::new()))
            }
            ResponseOutputItem::Reasoning(r) => {
                let state = State::Reasoning {
                    text: Vec::new(),
                    summary: Vec::new(),
                };
                (state, track::reasoning(r.id))
            }
            ResponseOutputItem::FunctionCall(_) | ResponseOutputItem::CustomToolCall(_) => {
                let custom = matches!(item, ResponseOutputItem::CustomToolCall(_));
                let decoded = decode(item, cx)?;
                let mut decoded = decoded.ok_or_else(|| error("output", "tool call is empty"))?;
                if let ItemBody::ToolCall(call) = &mut decoded.body {
                    call.input = match custom {
                        true => ToolInput::Text(String::new()),
                        false => ToolInput::Arguments(Bytes::new()),
                    };
                }
                self.tools = true;
                let sent = String::new();
                (State::Tool { sent, custom }, decoded)
            }
            _ => {
                let state = State::Whole;
                self.items.push(Slot {
                    identity,
                    output_index,
                    state,
                });
                return Ok(());
            }
        };
        self.items.push(Slot {
            identity,
            output_index,
            state,
        });
        out.push(EventBody::ItemStarted {
            at: item_at(at),
            item: Box::new(item),
        });
        Ok(())
    }

    fn slot(&mut self, output_index: i64) -> Result<(usize, &mut State)> {
        let at = self
            .items
            .iter()
            .position(|s| s.output_index == output_index);
        let at = at.ok_or_else(|| error("output_index", "output item was never added"))?;
        Ok((at, &mut self.items[at].state))
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        output_index: i64,
        part: usize,
        kind: PartKind,
        text: String,
        logprobs: Vec<Logprob>,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        cx.hold(text.len())?;
        let (item, State::Message { parts, open }) = self.slot(output_index)? else {
            return Err(error("output_text", "text outside an open message"));
        };
        part_text(item, parts, open, part, kind, text, logprobs, out)
    }

    fn part_done(
        &mut self,
        output_index: i64,
        n: usize,
        part: OutputContentPart,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        // Reasoning text is completed by its item.
        if matches!(part, OutputContentPart::Reasoning(_)) {
            return Ok(());
        }
        let decoded = cx.decode_piece(json!({
            "type": "message", "id": "", "role": "assistant", "status": "completed",
            "content": [value(&part, "content_part.done")?],
        }))?;
        let (item, State::Message { parts, open }) = self.slot(output_index)? else {
            return Err(error("content_part.done", "part outside an open message"));
        };
        for decoded in decoded {
            if let ItemBody::Message(message) = decoded.body {
                for part in message.content {
                    finish_part(item, parts, open, n, part, out)?;
                }
            }
        }
        Ok(())
    }

    /// Annotations of an open part wait for its end. Later ones are delivered at once.
    fn annotation(
        &mut self,
        output_index: i64,
        n: usize,
        number: usize,
        annotation: Value,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let size = annotation.to_string().len();
        let decoded = cx.decode_piece(json!({
            "type": "message", "id": "", "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": "", "annotations": [annotation]}],
        }))?;
        let slot = self
            .items
            .iter()
            .position(|s| s.output_index == output_index);
        for citation in track::citations(decoded) {
            let cited = match slot.map(|slot| &mut self.items[slot].state) {
                Some(State::Message { parts, .. }) => match parts.get_mut(n) {
                    Some(part) if part.finished => Some(&mut part.cited),
                    Some(part) => {
                        cx.hold(size)?;
                        part.announced.push(citation);
                        continue;
                    }
                    None => None,
                },
                Some(State::Done(cited)) => cited.get_mut(n),
                _ => None,
            };
            let (Some(slot), Some(cited)) = (slot, cited) else {
                let reason = "announced for a text that has not started";
                cx.report.loss("annotations", reason);
                continue;
            };
            if number >= *cited {
                *cited = number + 1;
                out.push(cite(slot, n, citation));
            }
        }
        Ok(())
    }

    fn reasoning(
        &mut self,
        output_index: i64,
        part: usize,
        summarized: bool,
        delta: String,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        cx.hold(delta.len())?;
        let (item, State::Reasoning { text, summary }) = self.slot(output_index)? else {
            return Err(error("reasoning", "reasoning text outside an open item"));
        };
        let sent = if summarized { summary } else { text };
        reasoning_text(item, sent, part, summarized, delta, out);
        Ok(())
    }

    fn arguments(
        &mut self,
        output_index: i64,
        delta: String,
        text: bool,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        cx.hold(delta.len())?;
        match self.slot(output_index)? {
            (item, State::Tool { sent, custom }) if *custom == text => {
                sent.push_str(&delta);
                tool_text(item, text, delta, out);
                Ok(())
            }
            _ => Err(error("output", "tool input does not match an open call")),
        }
    }

    /// Deliver what the deltas left out, then close the item.
    fn done(
        &mut self,
        output_index: i64,
        item: ResponseOutputItem,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        // Some items arrive complete, without an `added` event.
        if let Some(s) = self.items.iter().find(|s| s.output_index == output_index) {
            if s.identity.as_deref() != identity(&item) {
                return Err(error("output", "output item changed identity"));
            }
        } else {
            self.added(output_index, item.clone(), out, cx)?;
        }
        let decoded = decode(item, cx)?;
        let (at, state) = self.slot(output_index)?;
        let mut cited = Vec::new();
        let snapshot = match std::mem::replace(state, State::Done(Vec::new())) {
            State::Done(_) => return Err(error("output_index", "output item was finished twice")),
            State::Whole => {
                let decoded = match decoded {
                    // A page visit is one item without a result.
                    Some(item) if pairs(&item) => self.hosted.pass(item),
                    item => item,
                };
                let Some(decoded) = decoded else {
                    return Ok(());
                };
                self.tools |= matches!(
                    &decoded.body,
                    ItemBody::ToolCall(c) if !matches!(c.execution, Execution::Server)
                );
                Some(Box::new(decoded))
            }
            State::Message {
                mut parts,
                mut open,
            } => {
                if let Some(ItemBody::Message(message)) = decoded.map(|i| i.body) {
                    for (n, part) in message.content.into_iter().enumerate() {
                        finish_part(at, &mut parts, &mut open, n, part, out)?;
                    }
                }
                close_part(at, &mut open, out);
                cited = parts.iter().map(|part| part.cited).collect();
                None
            }
            State::Reasoning {
                mut text,
                mut summary,
            } => match decoded.map(|i| i.body) {
                Some(ItemBody::Reasoning(mut thought)) => {
                    for (n, full) in std::mem::take(&mut thought.text).iter().enumerate() {
                        let rest = remainder(text.get(n).map_or("", String::as_str), full)?;
                        reasoning_text(at, &mut text, n, false, rest, out);
                    }
                    for (n, full) in std::mem::take(&mut thought.summary).iter().enumerate() {
                        let rest = remainder(summary.get(n).map_or("", String::as_str), full)?;
                        reasoning_text(at, &mut summary, n, true, rest, out);
                    }
                    let mut item = track::reasoning(None);
                    item.body = ItemBody::Reasoning(thought);
                    track::signature(vec![item])
                }
                _ => None,
            },
            State::Tool { sent, custom } => {
                if let Some(ItemBody::ToolCall(call)) = decoded.map(|i| i.body) {
                    let full = match call.input {
                        ToolInput::Arguments(json) | ToolInput::Object(Json(json)) => {
                            String::from_utf8_lossy(&json).into_owned()
                        }
                        ToolInput::Text(text) => text,
                        _ => return Err(error("output", "unexpected tool input")),
                    };
                    tool_text(at, custom, remainder(&sent, &full)?, out);
                }
                None
            }
        };
        self.items[at].state = State::Done(cited);
        out.push(EventBody::ItemDone {
            at: item_at(at),
            snapshot,
        });
        Ok(())
    }

    /// The final response is authoritative, so it can cite more than the finished items.
    fn late(
        &mut self,
        slot: usize,
        item: ResponseOutputItem,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let State::Done(cited) = &self.items[slot].state else {
            return Ok(());
        };
        let ResponseOutputItem::Message(message) = &item else {
            return Ok(());
        };
        let more = message.content.iter().zip(cited).any(|(part, cited)| {
            matches!(part, OutputContent::Text(text) if text.annotations.len() > *cited)
        });
        if !more {
            return Ok(());
        }
        let cited = cited.clone();
        if let Some(ItemBody::Message(message)) = decode(item, cx)?.map(|item| item.body) {
            for (n, (part, cited)) in message.content.into_iter().zip(cited).enumerate() {
                let late = part.citations.into_iter().skip(cited);
                out.extend(late.map(|citation| cite(slot, n, citation)));
            }
        }
        Ok(())
    }

    fn finish(
        &mut self,
        mut response: GenerateContentResponseBody,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        // The final output may be empty although items were streamed, but items that
        // only appear here still count.
        for (n, item) in std::mem::take(&mut response.output).into_iter().enumerate() {
            let key = identity(&item);
            let known = self.items.iter().position(|s| match key {
                Some(k) => s.identity.as_deref() == Some(k),
                None => s.output_index == n as i64 && s.identity.is_none(),
            });
            if let Some(slot) = known
                && matches!(self.items[slot].state, State::Done(_))
            {
                self.late(slot, item, out, cx)?;
                continue;
            }
            let index = known.map_or(n as i64, |slot| self.items[slot].output_index);
            self.done(index, item, out, cx)?;
        }
        if self
            .items
            .iter()
            .any(|s| !matches!(s.state, State::Done(_)))
        {
            return Err(error(
                "output",
                "the response ended with an unfinished item",
            ));
        }
        for call in self.hosted.rest() {
            let at = self.items.len();
            self.items.push(Slot {
                identity: None,
                output_index: -1,
                state: State::Done(Vec::new()),
            });
            out.push(EventBody::ItemDone {
                at: item_at(at),
                snapshot: Some(Box::new(call)),
            });
        }
        let output = cx.decode(value(&response, "response")?)?;
        let mut track = Track::new(0);
        track.tools = self.tools;
        track::finish(output, &mut vec![track], out);
        Ok(())
    }
}

fn decode(item: ResponseOutputItem, cx: &mut Context) -> Result<Option<Item>> {
    Ok(cx.decode_piece(value(&item, "output")?)?.into_iter().next())
}

fn failed(failure: ResponseError) -> Result<GenerationError> {
    Ok(GenerationError {
        code: match value(&failure.code, "error.code")? {
            Value::String(code) => Some(code),
            _ => failure.type_,
        },
        message: failure.message,
        parameter: failure.param,
    })
}

fn remainder(sent: &str, full: &str) -> Result<String> {
    match full.strip_prefix(sent) {
        Some(rest) => Ok(rest.to_owned()),
        // An empty copy only omits what was streamed.
        None if full.is_empty() => Ok(String::new()),
        None => Err(error("output", "the finished item contradicts its deltas")),
    }
}

#[allow(clippy::too_many_arguments)]
fn part_text(
    item: usize,
    parts: &mut Vec<Sent>,
    open: &mut Option<usize>,
    part: usize,
    kind: PartKind,
    text: String,
    logprobs: Vec<Logprob>,
    out: &mut Vec<EventBody>,
) -> Result<()> {
    if part == parts.len() {
        // Some servers do not finish a part before the next one.
        if let Some((n, sent)) = open.and_then(|n| Some((n, parts.get_mut(n)?))) {
            sent.cited += sent.announced.len();
            let announced = sent.announced.drain(..);
            out.extend(announced.map(|citation| cite(item, n, citation)));
        }
        close_part(item, open, out);
        *open = Some(part);
        parts.push(Sent {
            kind,
            text: String::new(),
            finished: false,
            announced: Vec::new(),
            cited: 0,
        });
        out.push(EventBody::PartStarted {
            at: part_at(item, part),
            part: Box::new(track::part(match kind {
                PartKind::Text => Content::Text(String::new()),
                PartKind::Refusal => Content::Refusal(String::new()),
            })),
        });
    }
    if text.is_empty() && logprobs.is_empty() {
        return Ok(());
    }
    match parts.get_mut(part) {
        Some(sent) if *open == Some(part) && sent.kind == kind => sent.text.push_str(&text),
        _ => return Err(error("content_index", "text for a part that is not open")),
    }
    out.push(EventBody::Delta {
        at: part_at(item, part),
        delta: match kind {
            PartKind::Text => Delta::Text { text, logprobs },
            PartKind::Refusal => Delta::Refusal(text),
        },
    });
    Ok(())
}

/// Deliver the rest of a complete part, then its citations.
fn finish_part(
    item: usize,
    parts: &mut Vec<Sent>,
    open: &mut Option<usize>,
    n: usize,
    part: Part,
    out: &mut Vec<EventBody>,
) -> Result<()> {
    let (kind, full) = match part.body {
        Content::Text(text) => (PartKind::Text, text),
        Content::Refusal(text) => (PartKind::Refusal, text),
        _ => return Err(error("content", "unexpected message content")),
    };
    let rest = remainder(parts.get(n).map_or("", |p| p.text.as_str()), &full)?;
    part_text(item, parts, open, n, kind, rest, Vec::new(), out)?;
    // The next part may have ended this one already.
    if let Some(sent) = parts.get_mut(n).filter(|p| !p.finished) {
        sent.finished = true;
        let announced = std::mem::take(&mut sent.announced);
        let citations = match part.citations.len() < announced.len() {
            true => announced,
            false => part.citations,
        };
        let cited = sent.cited;
        sent.cited = cited.max(citations.len());
        let citations = citations.into_iter().skip(cited);
        out.extend(citations.map(|citation| cite(item, n, citation)));
        if *open == Some(n) {
            close_part(item, open, out);
        }
    }
    Ok(())
}

fn cite(item: usize, part: usize, citation: Citation) -> EventBody {
    EventBody::Delta {
        at: part_at(item, part),
        delta: Delta::Citation(citation),
    }
}

fn close_part(item: usize, open: &mut Option<usize>, out: &mut Vec<EventBody>) {
    if let Some(part) = open.take() {
        out.push(EventBody::PartDone {
            at: part_at(item, part),
            snapshot: None,
        });
    }
}

fn reasoning_text(
    item: usize,
    sent: &mut Vec<String>,
    index: usize,
    summary: bool,
    text: String,
    out: &mut Vec<EventBody>,
) {
    while sent.len() <= index {
        sent.push(String::new());
    }
    if text.is_empty() {
        return;
    }
    sent[index].push_str(&text);
    out.push(EventBody::Delta {
        at: part_at(item, if summary { 0 } else { index }),
        delta: match summary {
            true => Delta::Summary { index, text },
            false => Delta::Reasoning(text),
        },
    });
}

fn tool_text(item: usize, custom: bool, text: String, out: &mut Vec<EventBody>) {
    if !text.is_empty() {
        out.push(EventBody::ToolDelta {
            at: item_at(item),
            part: None,
            delta: match custom {
                true => ToolDelta::Text(text),
                false => ToolDelta::Arguments(Bytes::from(text)),
            },
        });
    }
}

fn item_at(item: usize) -> ItemIndex {
    ItemIndex { candidate: 0, item }
}

fn part_at(item: usize, part: usize) -> PartIndex {
    PartIndex {
        item: item_at(item),
        part,
    }
}

fn logprob(native: StreamLogprob) -> Option<Logprob> {
    let token = |text, logprob: serde_json::Number| {
        Some(Token {
            text,
            bytes: None,
            logprob: logprob.as_f64()?,
        })
    };
    Some(Logprob {
        token: token(native.token, native.logprob)?,
        alternatives: native
            .top_logprobs
            .into_iter()
            .flatten()
            .filter_map(|t| token(t.token?, t.logprob?))
            .collect(),
    })
}
