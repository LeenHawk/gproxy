//! Collect IR events back into whole items and responses.
use super::{
    error,
    native::{Context, Result},
};
use bytes::Bytes;
use gyrcora_ir::generation::*;

/// One item being assembled from its deltas.
pub struct Builder {
    item: Item,
    arguments: Vec<u8>,
}

impl Builder {
    pub fn new(item: Item) -> Self {
        Self {
            item,
            arguments: Vec::new(),
        }
    }

    pub fn delta(&mut self, part: usize, delta: Delta, cx: &mut Context) -> Result<()> {
        match (&mut self.item.body, delta) {
            (ItemBody::Message(message), delta) => {
                let Some(part) = message.content.get_mut(part) else {
                    return Err(error("stream", "delta for a part that has not started"));
                };
                match (&mut part.body, delta) {
                    (Content::Text(all), Delta::Text { text, .. })
                    | (Content::Refusal(all), Delta::Refusal(text)) => {
                        cx.hold(text.len())?;
                        all.push_str(&text);
                    }
                    (_, Delta::Citation(citation)) => part.citations.push(citation),
                    _ => return Err(error("stream", "delta does not match its part")),
                }
            }
            (ItemBody::Reasoning(thought), Delta::Reasoning(text)) => {
                cx.hold(text.len())?;
                match thought.text.get_mut(part) {
                    Some(all) => all.push_str(&text),
                    None => thought.text.push(text),
                }
            }
            (ItemBody::Reasoning(thought), Delta::Summary { index, text }) => {
                cx.hold(text.len())?;
                match thought.summary.get_mut(index) {
                    Some(all) => all.push_str(&text),
                    None => thought.summary.push(text),
                }
            }
            _ => return Err(error("stream", "delta does not match its item")),
        }
        Ok(())
    }

    pub fn tool_delta(&mut self, delta: ToolDelta, cx: &mut Context) -> Result<()> {
        let ItemBody::ToolCall(call) = &mut self.item.body else {
            return Err(error("stream", "tool delta outside a tool call"));
        };
        match (&mut call.input, delta) {
            (_, ToolDelta::Arguments(json)) => {
                cx.hold(json.len())?;
                self.arguments.extend_from_slice(&json);
            }
            (ToolInput::Text(all), ToolDelta::Text(text)) => {
                cx.hold(text.len())?;
                all.push_str(&text);
            }
            _ => return Err(error("stream", "delta does not match its tool call")),
        }
        Ok(())
    }

    pub fn part_started(&mut self, part: Part) {
        if let ItemBody::Message(message) = &mut self.item.body {
            message.content.push(part);
        }
    }

    pub fn part_done(&mut self, part: usize, snapshot: Option<Box<Part>>) {
        if let Some(snapshot) = snapshot
            && let ItemBody::Message(message) = &mut self.item.body
            && let Some(part) = message.content.get_mut(part)
        {
            part.signature = snapshot.signature;
            part.citations.extend(snapshot.citations);
        }
    }

    pub fn finish(mut self, snapshot: Option<Box<Item>>) -> Item {
        match &mut self.item.body {
            ItemBody::ToolCall(call) => {
                if matches!(call.input, ToolInput::Arguments(_)) {
                    call.input = ToolInput::Arguments(Bytes::from(self.arguments));
                }
                // A signature may only be known after the arguments.
                if let Some(ItemBody::ToolCall(last)) = snapshot.map(|s| s.body) {
                    call.signature = last.signature.or(call.signature.take());
                }
            }
            ItemBody::Reasoning(thought) => {
                if let Some(ItemBody::Reasoning(last)) = snapshot.map(|s| s.body) {
                    thought.encrypted = last.encrypted.or(thought.encrypted.take());
                    thought.redacted = last.redacted.or(thought.redacted.take());
                }
            }
            _ => {}
        }
        self.item
    }
}

/// Endings and usage can precede the last event, but every client needs them together.
#[derive(Default)]
pub struct Tail {
    finishes: Vec<(usize, Finish)>,
    usage: Option<Usage>,
}

impl Tail {
    pub fn finish(&mut self, candidate: usize, finish: Finish) {
        self.finishes.push((candidate, finish));
    }

    /// Every decoder merges partial counts itself and reports a snapshot.
    pub fn usage(&mut self, counts: Usage) {
        self.usage = Some(counts);
    }

    /// The final response without items.
    pub fn complete(&mut self, snapshot: Option<Box<Output>>) -> Output {
        let mut output = snapshot.map(|s| *s).unwrap_or_default();
        for (index, finish) in self.finishes.drain(..) {
            candidate(&mut output, index).finish = Some(finish);
        }
        output.usage = self.usage.take();
        output.candidates.sort_by_key(|c| c.index);
        output
    }
}

fn candidate(output: &mut Output, index: usize) -> &mut Candidate {
    let at = output.candidates.iter().position(|c| c.index == index);
    let at = at.unwrap_or_else(|| {
        output.candidates.push(Candidate {
            index,
            items: Vec::new(),
            finish: None,
            continuation_token: None,
            logprobs: Vec::new(),
            grounding: Vec::new(),
            safety: Vec::new(),
        });
        output.candidates.len() - 1
    });
    &mut output.candidates[at]
}

#[derive(Default)]
pub struct Fold {
    open: Vec<(ItemIndex, Builder)>,
    done: Vec<(ItemIndex, Item)>,
    logprobs: Vec<(usize, Vec<Logprob>)>,
    tail: Tail,
}

impl Fold {
    /// Return the response at the terminal event. A failure becomes an error because a
    /// complete response cannot show that its content was cut short.
    pub fn event(&mut self, event: EventBody, cx: &mut Context) -> Result<Option<Output>> {
        match event {
            EventBody::Started { .. } | EventBody::Status(_) => {}
            EventBody::ItemStarted { at, item } => self.open.push((at, Builder::new(*item))),
            EventBody::PartStarted { at, part } => self.builder(&at.item)?.part_started(*part),
            // Citations can follow an item that has ended.
            EventBody::Delta {
                at,
                delta: Delta::Citation(citation),
            } if let Some((_, item)) = self.done.iter_mut().find(|(i, _)| same(i, &at.item)) => {
                let ItemBody::Message(message) = &mut item.body else {
                    return Err(error("stream", "a citation outside of a message"));
                };
                let part = message.content.get_mut(at.part);
                part.ok_or_else(|| error("stream", "a citation of an unknown part"))?
                    .citations
                    .push(citation);
            }
            EventBody::Delta { at, mut delta } => {
                if let Delta::Text { logprobs, .. } = &mut delta
                    && !logprobs.is_empty()
                {
                    self.logprobs
                        .push((at.item.candidate, std::mem::take(logprobs)));
                }
                self.builder(&at.item)?.delta(at.part, delta, cx)?;
            }
            EventBody::ToolDelta { at, delta, .. } => self.builder(&at)?.tool_delta(delta, cx)?,
            EventBody::PartDone { at, snapshot } => {
                self.builder(&at.item)?.part_done(at.part, snapshot);
            }
            EventBody::ItemDone { at, snapshot } => {
                let open = self.open.iter().position(|(open, _)| same(open, &at));
                match open.map(|n| self.open.swap_remove(n)) {
                    Some((at, builder)) => self.done.push((at, builder.finish(snapshot))),
                    None => self.done.extend(snapshot.map(|item| (at, *item))),
                }
            }
            EventBody::CandidateDone {
                candidate, finish, ..
            } => self.tail.finish(candidate, finish),
            EventBody::Usage { counts, .. } => self.tail.usage(*counts),
            EventBody::Completed { snapshot } => {
                let mut output = self.tail.complete(snapshot);
                self.done.sort_by_key(|(at, _)| (at.candidate, at.item));
                for (at, item) in self.done.drain(..) {
                    candidate(&mut output, at.candidate).items.push(item);
                }
                for (index, logprobs) in self.logprobs.drain(..) {
                    candidate(&mut output, index).logprobs.extend(logprobs);
                }
                return Ok(Some(output));
            }
            EventBody::Failed(failure) => return Err(error("response.error", failure.message)),
        }
        Ok(None)
    }

    fn builder(&mut self, at: &ItemIndex) -> Result<&mut Builder> {
        let open = self.open.iter_mut().find(|(open, _)| same(open, at));
        open.map(|(_, builder)| builder)
            .ok_or_else(|| error("stream", "delta for an item that is not open"))
    }
}

pub fn same(a: &ItemIndex, b: &ItemIndex) -> bool {
    (a.candidate, a.item) == (b.candidate, b.item)
}
