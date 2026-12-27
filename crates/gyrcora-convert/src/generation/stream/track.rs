//! Item boundaries of one candidate, and the expansion of whole items into events.
//!
//! Every decoder produces the same sequence. An item starts once, its parts do not
//! overlap, and it ends once. Snapshots carry only what the deltas could not, such as
//! signatures. An item without incremental content arrives as a lone `ItemDone` whose
//! snapshot is the whole item.
use crate::generation::{
    hosted::{self, Pending},
    response::{
        cite::spread,
        items::{character_range, characters},
    },
    stream::native::{Context, Result},
};
use bytes::Bytes;
use gyrcora_ir::generation::*;

pub struct Track {
    pub candidate: usize,
    next: usize,
    open: Option<Open>,
    /// The client is expected to run at least one tool.
    pub tools: bool,
    /// Attached to the next text delta when the source reports them separately.
    pub logprobs: Vec<Logprob>,
    /// Visible text parts so far, which citations can refer to after they have ended.
    pub passages: Vec<Passage>,
    /// Keep the text of the passages, for decoders that need it to resolve positions.
    pub quotes: bool,
    /// Native parts and items so far, as far as they are told apart.
    places: usize,
    /// Signature of the open text part, which ends with it.
    pub signature: Option<Sealed>,
    /// Sources that arrived before any text.
    grounding: Vec<Citation>,
    /// Open calls without any arguments yet. They end up with an empty object.
    silent: Vec<usize>,
    /// Signature of the open reasoning item.
    pub seal: Option<Box<Item>>,
    hosted: Pending,
}

pub struct Passage {
    pub at: PartIndex,
    /// The place among all native parts.
    pub place: usize,
    pub characters: u64,
    pub text: String,
}

struct Open {
    item: usize,
    part: usize,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The kind of the open part, if any.
    Message(Option<PartKind>),
    Reasoning,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    Text,
    Refusal,
}

pub fn of(tracks: &mut Vec<Track>, candidate: usize) -> &mut Track {
    let at = tracks.iter().position(|t| t.candidate == candidate);
    let at = at.unwrap_or_else(|| {
        tracks.push(Track::new(candidate));
        tracks.len() - 1
    });
    &mut tracks[at]
}

impl Track {
    pub fn new(candidate: usize) -> Self {
        Self {
            candidate,
            next: 0,
            open: None,
            tools: false,
            logprobs: Vec::new(),
            passages: Vec::new(),
            quotes: false,
            places: 0,
            signature: None,
            grounding: Vec::new(),
            silent: Vec::new(),
            seal: None,
            hosted: Pending::default(),
        }
    }

    fn item_at(&self, item: usize) -> ItemIndex {
        ItemIndex {
            candidate: self.candidate,
            item,
        }
    }

    fn allocate(&mut self) -> usize {
        self.places += 1;
        self.next += 1;
        self.next - 1
    }

    pub fn start(&mut self, item: Item, out: &mut Vec<EventBody>) -> usize {
        let number = self.allocate();
        out.push(EventBody::ItemStarted {
            at: self.item_at(number),
            item: Box::new(item),
        });
        number
    }

    fn message(&mut self, item: Item, out: &mut Vec<EventBody>) {
        self.close(out);
        let item = self.start(item, out);
        // Only its parts count.
        self.places -= 1;
        self.open = Some(Open {
            item,
            part: 0,
            kind: Kind::Message(None),
        });
    }

    fn part(&mut self, kind: PartKind, out: &mut Vec<EventBody>) -> PartIndex {
        if !matches!(
            self.open,
            Some(Open {
                kind: Kind::Message(_),
                ..
            })
        ) {
            self.message(message(None, None, Vec::new()), out);
        }
        if !matches!(self.open, Some(Open { kind: Kind::Message(Some(k)), .. }) if k == kind) {
            self.close_part(None, out);
            if let Some(open) = &mut self.open {
                open.kind = Kind::Message(Some(kind));
            }
            out.push(EventBody::PartStarted {
                at: self.at(),
                part: Box::new(part(match kind {
                    PartKind::Text => Content::Text(String::new()),
                    PartKind::Refusal => Content::Refusal(String::new()),
                })),
            });
            if kind == PartKind::Text {
                self.passages.push(Passage {
                    at: self.at(),
                    place: self.places,
                    characters: 0,
                    text: String::new(),
                });
            }
            self.places += 1;
        }
        self.at()
    }

    fn at(&self) -> PartIndex {
        let (item, part) = self.open.as_ref().map_or((0, 0), |o| (o.item, o.part));
        PartIndex {
            item: self.item_at(item),
            part,
        }
    }

    pub fn text(&mut self, text: String, mut logprobs: Vec<Logprob>, out: &mut Vec<EventBody>) {
        if text.is_empty() && logprobs.is_empty() {
            return;
        }
        // A signature covers the text before it.
        if self.signature.is_some() && !text.is_empty() {
            self.close_part(None, out);
        }
        let at = self.part(PartKind::Text, out);
        if let Some(passage) = self.passages.last_mut() {
            passage.characters += characters(&text);
            if self.quotes {
                passage.text.push_str(&text);
            }
        }
        if logprobs.is_empty() {
            logprobs = std::mem::take(&mut self.logprobs);
        }
        let delta = Delta::Text { text, logprobs };
        out.push(EventBody::Delta { at, delta });
    }

    pub fn refusal(&mut self, text: String, out: &mut Vec<EventBody>) {
        if !text.is_empty() {
            let at = self.part(PartKind::Refusal, out);
            let delta = Delta::Refusal(text);
            out.push(EventBody::Delta { at, delta });
        }
    }

    pub fn in_text(&self) -> bool {
        matches!(
            self.open,
            Some(Open {
                kind: Kind::Message(Some(PartKind::Text)),
                ..
            })
        )
    }

    /// Deliver a citation of any earlier text. Its position counts characters of the part.
    pub fn cite(&mut self, at: PartIndex, citation: Citation, out: &mut Vec<EventBody>) {
        let delta = Delta::Citation(citation);
        out.push(EventBody::Delta { at, delta });
    }

    /// A source without a position goes with the last text.
    pub fn ground(&mut self, mut citation: Citation, out: &mut Vec<EventBody>) {
        citation.target = None;
        match self.passages.last().map(|passage| at(&passage.at)) {
            Some(at) => self.cite(at, citation, out),
            None => self.grounding.push(citation),
        }
    }

    /// Deliver a citation whose position counts characters from the start of `passages`,
    /// once for each part it covers. Return it when that text has not arrived.
    pub fn spread(
        &mut self,
        first: usize,
        citation: Citation,
        out: &mut Vec<EventBody>,
    ) -> Option<Citation> {
        let passages = self.passages.get(first..).unwrap_or_default();
        let lengths = passages.iter().map(|passage| passage.characters);
        let found = citation
            .target
            .and_then(|target| spread(lengths, target.start, target.end));
        let Some(found) = found else {
            return Some(citation);
        };
        for (n, start, end) in found {
            let part = at(&self.passages[first + n].at);
            let target = Some(Span {
                start,
                end,
                unit: Unit::Character,
            });
            let citation = Citation {
                target,
                ..citation.clone()
            };
            self.cite(part, citation, out);
        }
        None
    }

    pub fn think(&mut self, out: &mut Vec<EventBody>) -> PartIndex {
        if !matches!(
            self.open,
            Some(Open {
                kind: Kind::Reasoning,
                ..
            })
        ) {
            self.close(out);
            let item = self.start(reasoning(None), out);
            self.open = Some(Open {
                item,
                part: 0,
                kind: Kind::Reasoning,
            });
        }
        self.at()
    }

    pub fn reasoning(&mut self, text: String, out: &mut Vec<EventBody>) {
        if !text.is_empty() {
            let at = self.think(out);
            let delta = Delta::Reasoning(text);
            out.push(EventBody::Delta { at, delta });
        }
    }

    pub fn summary(&mut self, index: usize, text: String, out: &mut Vec<EventBody>) {
        if !text.is_empty() {
            let at = self.think(out);
            let delta = Delta::Summary { index, text };
            out.push(EventBody::Delta { at, delta });
        }
    }

    pub fn close_part(&mut self, snapshot: Option<Part>, out: &mut Vec<EventBody>) {
        if !matches!(
            self.open,
            Some(Open {
                kind: Kind::Message(Some(_)),
                ..
            })
        ) {
            return;
        }
        let snapshot = snapshot.or_else(|| {
            let mut signed = part(Content::Text(String::new()));
            signed.signature = Some(self.signature.take()?);
            Some(signed)
        });
        out.push(EventBody::PartDone {
            at: self.at(),
            snapshot: snapshot.map(Box::new),
        });
        if let Some(open) = &mut self.open {
            open.kind = Kind::Message(None);
            open.part += 1;
        }
    }

    /// End the open message or reasoning item. Tool calls end on their own.
    pub fn close(&mut self, out: &mut Vec<EventBody>) {
        self.close_part(None, out);
        if let Some(open) = self.open.take() {
            out.push(EventBody::ItemDone {
                at: self.item_at(open.item),
                snapshot: self.seal.take(),
            });
        }
    }

    /// Start a tool call whose arguments follow. Several can stay open at once.
    pub fn tool(&mut self, mut item: Item, out: &mut Vec<EventBody>) -> usize {
        self.close(out);
        self.tools |= calls_client(&item);
        let mut json = false;
        if let ItemBody::ToolCall(call) = &mut item.body {
            json = !matches!(call.input, ToolInput::Text(_));
            call.input = match json {
                true => ToolInput::Arguments(Bytes::new()),
                false => ToolInput::Text(String::new()),
            };
        }
        let item = self.start(item, out);
        if json {
            self.silent.push(item);
        }
        item
    }

    pub fn tool_delta(&mut self, item: usize, delta: ToolDelta, out: &mut Vec<EventBody>) {
        match &delta {
            ToolDelta::Arguments(json) if json.is_empty() => return,
            ToolDelta::Arguments(_) => self.silent.retain(|i| *i != item),
            _ => {}
        }
        out.push(EventBody::ToolDelta {
            at: self.item_at(item),
            part: None,
            delta,
        });
    }

    pub fn done(&mut self, item: usize, snapshot: Option<Box<Item>>, out: &mut Vec<EventBody>) {
        if self.silent.contains(&item) {
            self.tool_delta(item, ToolDelta::Arguments(Bytes::from_static(b"{}")), out);
        }
        out.push(EventBody::ItemDone {
            at: self.item_at(item),
            snapshot,
        });
    }

    pub(crate) fn whole(&mut self, item: Item, out: &mut Vec<EventBody>) {
        self.close(out);
        self.tools |= calls_client(&item);
        let number = self.allocate();
        self.done(number, Some(Box::new(item)), out);
    }

    /// Expand one native piece of a stream. The result of code can come in a later one,
    /// and `id` is what the provider calls the two.
    pub fn piece(
        &mut self,
        id: Option<String>,
        item: Item,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let size = hosted::size(&item);
        match self.hosted.piece(id, item) {
            Some(item) => self.expand(item, out),
            None => {
                self.wait(out);
                cx.hold(size)?;
            }
        }
        Ok(())
    }

    /// Expand a complete item. A trailing text part stays open for late citations.
    pub fn item(&mut self, item: Item, out: &mut Vec<EventBody>) {
        match self.hosted.pass(item) {
            Some(item) => self.expand(item, out),
            None => self.wait(out),
        }
    }

    /// A call that waits still ends the text before it and counts as a native part.
    fn wait(&mut self, out: &mut Vec<EventBody>) {
        self.close(out);
        self.places += 1;
    }

    /// Show what still waits, as no result can follow.
    pub fn release(&mut self, out: &mut Vec<EventBody>) {
        for item in self.hosted.rest() {
            self.whole(item, out);
        }
    }

    fn expand(&mut self, item: Item, out: &mut Vec<EventBody>) {
        let Item { id, status, body } = item;
        match body {
            ItemBody::Message(m) if matches!(m.role, Role::Assistant) => {
                self.close(out);
                let mut head = Some((id, m.phase));
                let mut parts = m.content.into_iter().peekable();
                while let Some(part) = parts.next() {
                    // Clients can only show a hosted result together with its call.
                    if parts.peek().is_some_and(is_result) && is_hosted_call(&part) {
                        let mut run = vec![part];
                        while let Some(result) = parts.next_if(is_result) {
                            run.push(result);
                        }
                        self.whole(message(None, None, run), out);
                        continue;
                    }
                    self.content(part, &mut head, out);
                }
            }
            ItemBody::Reasoning(t) if t.text.iter().chain(&t.summary).any(|v| !v.is_empty()) => {
                self.close(out);
                let started = self.start(reasoning(id), out);
                self.open = Some(Open {
                    item: started,
                    part: 0,
                    kind: Kind::Reasoning,
                });
                for text in t.text {
                    self.reasoning(text, out);
                }
                for (index, text) in t.summary.into_iter().enumerate() {
                    self.summary(index, text, out);
                }
                self.seal = seal(t.encrypted, t.redacted);
                self.close(out);
            }
            ItemBody::ToolCall(mut call) if !matches!(call.execution, Execution::Server) => {
                let empty = ToolInput::Arguments(Bytes::new());
                let delta = match std::mem::replace(&mut call.input, empty) {
                    ToolInput::Arguments(json) | ToolInput::Object(Json(json)) => {
                        ToolDelta::Arguments(json)
                    }
                    ToolInput::Text(text) => {
                        call.input = ToolInput::Text(String::new());
                        ToolDelta::Text(text)
                    }
                    input => {
                        call.input = input;
                        let body = ItemBody::ToolCall(call);
                        return self.whole(Item { id, status, body }, out);
                    }
                };
                let body = ItemBody::ToolCall(call);
                let number = self.tool(Item { id, status, body }, out);
                self.tool_delta(number, delta, out);
                self.done(number, None, out);
            }
            body => self.whole(Item { id, status, body }, out),
        }
    }

    /// Text streams. Other content becomes an item of its own.
    fn content(
        &mut self,
        mut part: Part,
        head: &mut Option<(Option<String>, Option<String>)>,
        out: &mut Vec<EventBody>,
    ) {
        let whole = |body| Item {
            id: None,
            status: None,
            body,
        };
        match &mut part.body {
            Content::Text(text) if text.is_empty() && part.signature.is_some() => {
                self.whole(message(None, None, vec![part]), out);
            }
            Content::Text(text) | Content::Refusal(text) => {
                let text = std::mem::take(text);
                if let Some((id, phase)) = head.take() {
                    self.message(message(id, phase, Vec::new()), out);
                }
                self.close_part(None, out);
                let mut citations = std::mem::take(&mut part.citations);
                for target in citations.iter_mut().filter_map(|c| c.target.as_mut()) {
                    if target.unit == Unit::Utf8Byte
                        && let Some((start, end)) = character_range(target, &text)
                    {
                        *target = Span {
                            start,
                            end,
                            unit: Unit::Character,
                        };
                    }
                }
                let shown = !text.is_empty();
                if matches!(part.body, Content::Refusal(_)) {
                    self.refusal(text, out);
                } else {
                    self.text(text, Vec::new(), out);
                }
                for citation in citations {
                    match self.passages.last() {
                        Some(passage) if shown => {
                            let at = at(&passage.at);
                            self.cite(at, citation, out);
                        }
                        _ => self.ground(citation, out),
                    }
                }
                if part.signature.is_some() {
                    self.close_part(Some(part), out);
                }
            }
            Content::Reasoning(_) | Content::ToolCall(_) => match part.body {
                Content::Reasoning(t) => self.item(whole(ItemBody::Reasoning(t)), out),
                Content::ToolCall(c) => self.item(whole(ItemBody::ToolCall(c)), out),
                _ => {}
            },
            _ => self.whole(message(None, None, vec![part]), out),
        }
    }
}

/// End a response. Items left in the output, all of them for a complete response, come
/// first. The snapshot keeps the response-level fields that have no event of their own.
pub fn finish(mut output: Output, tracks: &mut Vec<Track>, out: &mut Vec<EventBody>) {
    match output.status.take() {
        Some(Status::Failed(error)) => return out.push(EventBody::Failed(error)),
        Some(status @ (Status::Queued | Status::InProgress | Status::Cancelled)) => {
            let cancelled = matches!(status, Status::Cancelled);
            return out.push(EventBody::Failed(GenerationError {
                code: None,
                message: if cancelled {
                    "the upstream response was cancelled".into()
                } else {
                    "the upstream response has not finished".into()
                },
                parameter: None,
            }));
        }
        _ => {}
    }
    for candidate in &mut output.candidates {
        let track = of(tracks, candidate.index);
        track.logprobs.append(&mut candidate.logprobs);
        for item in std::mem::take(&mut candidate.items) {
            track.item(item, out);
        }
        candidate.logprobs = std::mem::take(&mut track.logprobs);
        for citation in std::mem::take(&mut candidate.grounding) {
            track.ground(citation, out);
        }
        track.release(out);
        // Without any text the client may still show them next to the answer.
        candidate.grounding.append(&mut track.grounding);
        track.close(out);
        if let Some(finish) = candidate.finish.take() {
            out.push(EventBody::CandidateDone {
                candidate: candidate.index,
                // Several protocols report a plain stop next to pending tool calls.
                finish: match finish {
                    Finish::EndTurn if track.tools => Finish::ToolCalls,
                    finish => finish,
                },
            });
        }
    }
    if let Some(usage) = output.usage.take() {
        out.push(EventBody::Usage {
            mode: UsageMode::Snapshot,
            counts: Box::new(usage),
        });
    }
    out.push(EventBody::Completed {
        snapshot: Some(Box::new(output)),
    });
}

pub fn at(at: &PartIndex) -> PartIndex {
    PartIndex {
        item: ItemIndex { ..at.item },
        part: at.part,
    }
}

fn is_hosted_call(part: &Part) -> bool {
    match &part.body {
        Content::ExecutableCode { .. } => true,
        Content::ToolCall(call) => matches!(call.execution, Execution::Server),
        _ => false,
    }
}

fn is_result(part: &Part) -> bool {
    matches!(
        part.body,
        Content::CodeResult { .. } | Content::ToolResult(_)
    )
}

fn calls_client(item: &Item) -> bool {
    matches!(&item.body, ItemBody::ToolCall(call) if !matches!(call.execution, Execution::Server))
}

pub fn message(id: Option<String>, phase: Option<String>, content: Vec<Part>) -> Item {
    Item {
        id,
        status: None,
        body: ItemBody::Message(Message {
            role: Role::Assistant,
            name: None,
            phase,
            content,
        }),
    }
}

pub fn reasoning(id: Option<String>) -> Item {
    Item {
        id,
        status: None,
        body: ItemBody::Reasoning(Thought {
            text: Vec::new(),
            summary: Vec::new(),
            encrypted: None,
            redacted: None,
        }),
    }
}

/// The call without its input, to encode the name and ID before the input is known.
pub fn tool_head(item: &Item, call: &ToolCall) -> Item {
    Item {
        id: item.id.clone(),
        status: None,
        body: ItemBody::ToolCall(ToolCall {
            call_id: call.call_id.clone(),
            tool: ToolName {
                namespace: call.tool.namespace.clone(),
                name: call.tool.name.clone(),
            },
            execution: Execution::Client,
            input: match call.input {
                ToolInput::Text(_) => ToolInput::Text(String::new()),
                _ => ToolInput::Arguments(Bytes::from_static(b"{}")),
            },
            signature: call.signature.as_ref().map(|s| Sealed {
                source: s.source.clone(),
                model: s.model.clone(),
                value: s.value.clone(),
            }),
        }),
    }
}

pub fn part(body: Content) -> Part {
    Part {
        body,
        signature: None,
        cache_control: None,
        citations: Vec::new(),
    }
}

fn seal(encrypted: Option<Sealed>, redacted: Option<Sealed>) -> Option<Box<Item>> {
    if encrypted.is_none() && redacted.is_none() {
        return None;
    }
    let mut item = reasoning(None);
    if let ItemBody::Reasoning(thought) = &mut item.body {
        thought.encrypted = encrypted;
        thought.redacted = redacted;
    }
    Some(Box::new(item))
}

/// The citations of decoded items, in order.
pub fn citations(items: Vec<Item>) -> impl Iterator<Item = Citation> {
    let parts = items.into_iter().flat_map(|item| match item.body {
        ItemBody::Message(message) => message.content,
        _ => Vec::new(),
    });
    parts.flat_map(|part| part.citations)
}

/// Keep the signature of a decoded reasoning item whose text was already streamed.
pub fn signature(items: Vec<Item>) -> Option<Box<Item>> {
    items.into_iter().find_map(|item| match item.body {
        ItemBody::Reasoning(t) => seal(t.encrypted, t.redacted).map(|mut seal| {
            seal.id = item.id;
            seal
        }),
        ItemBody::Message(m) => m.content.into_iter().find_map(|p| match p.body {
            Content::Reasoning(t) => seal(t.encrypted.or(p.signature), t.redacted),
            _ => None,
        }),
        _ => None,
    })
}
