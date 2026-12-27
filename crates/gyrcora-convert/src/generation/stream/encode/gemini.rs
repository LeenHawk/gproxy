//! Gemini function calls are whole parts. Items of one candidate are written in order.
use super::{Builder, Class, Encode, Order, Tail, Visible, classify, sse, track};
use crate::generation::{
    response::Grounding,
    stream::{
        error,
        native::{Context, Result},
    },
};
use gyrcora_ir::generation::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Encoder {
    array_started: bool,
    order: Order,
    ready: Vec<EventBody>,
    /// Candidates progress independently.
    items: Vec<(usize, Current)>,
    answers: Vec<Answer>,
    tail: Tail,
}

/// What the citations of a candidate refer to. Clients join neighboring pieces of one
/// kind, and count the bytes of the joined part.
#[derive(Default)]
struct Answer {
    index: usize,
    parts: usize,
    run: Run,
    passages: Vec<Passage>,
    grounding: Grounding,
}

#[derive(Default, PartialEq, Eq)]
enum Run {
    #[default]
    None,
    /// The bytes written so far.
    Text(usize),
    Thought,
}

/// A text part of the IR within the native part at `place`.
struct Passage {
    item: usize,
    part: usize,
    place: usize,
    before: usize,
    text: String,
}

impl Answer {
    fn text(&mut self, at: &PartIndex, text: &str) {
        if !matches!(self.run, Run::Text(_)) {
            self.run = Run::Text(0);
            self.parts += 1;
        }
        let Run::Text(written) = &mut self.run else {
            return;
        };
        let known = self.passages.last_mut();
        match known.filter(|p| (p.item, p.part) == (at.item.item, at.part)) {
            Some(passage) => passage.text.push_str(text),
            None => self.passages.push(Passage {
                item: at.item.item,
                part: at.part,
                place: self.parts - 1,
                before: *written,
                text: text.to_owned(),
            }),
        }
        *written += text.len();
    }

    fn thought(&mut self) {
        if self.run != Run::Thought {
            self.run = Run::Thought;
            self.parts += 1;
        }
    }
}

enum Current {
    Message,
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

    fn answer(&mut self, candidate: usize) -> &mut Answer {
        let at = self.answers.iter().position(|a| a.index == candidate);
        let at = at.unwrap_or_else(|| {
            self.answers.push(Answer {
                index: candidate,
                ..Answer::default()
            });
            self.answers.len() - 1
        });
        &mut self.answers[at]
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
        self.answer(index).text(at, &text);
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

    fn cite(&mut self, at: &PartIndex, citations: Vec<Citation>, cx: &mut Context) {
        let answer = self.answer(at.item.candidate);
        let mut passages = answer.passages.iter();
        let passage = passages.rfind(|p| (p.item, p.part) == (at.item.item, at.part));
        let (place, before, text) =
            passage.map_or((0, 0, ""), |p| (p.place, p.before, p.text.as_str()));
        for citation in citations {
            let report = &mut cx.report;
            answer.grounding.cite(citation, place, before, text, report);
        }
    }

    fn write(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()> {
        match event {
            EventBody::ItemStarted { at, item } => {
                let item = match &item.body {
                    ItemBody::Message(_) => Current::Message,
                    ItemBody::Reasoning(_) => Current::Reasoning(Visible::default()),
                    _ => Current::Whole(Box::new(Builder::new(*item))),
                };
                self.items.push((at.candidate, item));
            }
            EventBody::Delta { at, delta } => {
                let index = at.item.candidate;
                match (self.current(index), delta) {
                    // They can also belong to an item that has ended. The metadata of the
                    // last record lists the sources of all text.
                    (_, Delta::Citation(citation)) => self.cite(&at, vec![citation], cx),
                    (Some(Current::Whole(builder)), delta) => builder.delta(at.part, delta, cx)?,
                    (Some(Current::Reasoning(visible)), delta) => {
                        if let Some(text) = visible.text(delta, cx) {
                            self.answer(index).thought();
                            self.parts(index, json!([{"text": text, "thought": true}]), cx, out);
                        }
                    }
                    (_, Delta::Text { text, logprobs }) => {
                        self.text(&at, text, logprobs, cx, out)?;
                    }
                    (_, Delta::Refusal(text)) => self.text(&at, text, Vec::new(), cx, out)?,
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
                if let Some(part) = snapshot {
                    self.cite(&at, part.citations, cx);
                    if part.signature.is_some() {
                        // The text was streamed before its signature was known.
                        let mut empty = track::part(Content::Text(String::new()));
                        empty.signature = part.signature;
                        let item = track::message(None, None, vec![empty]);
                        let parts = cx.encode_pieces(item)?;
                        if !parts.is_empty() {
                            let index = at.item.candidate;
                            self.parts(index, parts.into(), cx, out);
                            // It ends the part, so later text is another one.
                            self.answer(index).run = Run::None;
                        }
                    }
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
                    let mut native = cx.encode_items(vec![item])?;
                    let parts = native["content"]["parts"].take();
                    let answer = self.answer(index);
                    let queries = native["groundingMetadata"]["webSearchQueries"].take();
                    if let Value::Array(queries) = queries {
                        let queries = queries.iter().filter_map(Value::as_str);
                        let queries = queries.map(str::to_owned);
                        answer.grounding.queries.extend(queries);
                    }
                    if let Some(count) = parts.as_array().map(Vec::len).filter(|n| *n > 0) {
                        // A lone signature belongs to the thought before it.
                        let seal = parts[0]["thought"] == true && answer.run == Run::Thought;
                        answer.parts += count - usize::from(seal);
                        answer.run = Run::None;
                        self.parts(index, parts, cx, out);
                    }
                }
            }
            EventBody::CandidateDone { candidate, finish } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => {
                let mut output = self.tail.complete(snapshot);
                for candidate in &mut output.candidates {
                    let grounding = &mut self.answer(candidate.index).grounding;
                    for citation in std::mem::take(&mut candidate.grounding) {
                        grounding.cite(citation, 0, 0, "", &mut cx.report);
                    }
                }
                let mut body = cx.encode(output)?;
                if let Some(candidates) = body["candidates"].as_array_mut() {
                    for candidate in candidates {
                        let index = candidate["index"].as_u64().unwrap_or_default() as usize;
                        let grounding = std::mem::take(&mut self.answer(index).grounding);
                        if let Some(grounding) = grounding.finish() {
                            candidate["groundingMetadata"] = grounding;
                        }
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
            Class::Overflow | Class::Invalid => (400, "INVALID_ARGUMENT"),
            Class::Other => (500, "INTERNAL"),
        };
        let error = json!({"code": code, "message": failure.message, "status": status});
        self.record(cx, &json!({"error": error}), true, out);
    }
}
