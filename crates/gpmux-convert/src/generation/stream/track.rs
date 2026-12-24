//! Item boundaries of one candidate, and the expansion of whole items into events.
//!
//! Every decoder produces the same sequence. An item starts once, its parts do not
//! overlap, and it ends once. Snapshots carry only what the deltas could not, such as
//! signatures. An item without incremental content arrives as a lone `ItemDone` whose
//! snapshot is the whole item.
use bytes::Bytes;
use gpmux_ir::generation::*;

pub struct Track {
    pub candidate: usize,
    next: usize,
    open: Option<Open>,
    /// The client is expected to run at least one tool.
    pub tools: bool,
    /// Attached to the next text delta when the source reports them separately.
    pub logprobs: Vec<Logprob>,
    /// Text of the current part, for decoders that resolve positions afterwards.
    pub text: Option<String>,
    /// Open calls without any arguments yet. They end up with an empty object.
    silent: Vec<usize>,
    /// Signature of the open reasoning item.
    pub seal: Option<Box<Item>>,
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
            text: None,
            silent: Vec::new(),
            seal: None,
        }
    }

    fn item_at(&self, item: usize) -> ItemIndex {
        ItemIndex {
            candidate: self.candidate,
            item,
        }
    }

    fn allocate(&mut self) -> usize {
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
        let at = self.part(PartKind::Text, out);
        if let Some(all) = &mut self.text {
            all.push_str(&text);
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

    /// Positions become character offsets, which every client codec can convert again.
    pub fn citation(&mut self, mut citation: Citation, out: &mut Vec<EventBody>) {
        if let Some(target) = &mut citation.target
            && matches!(target.unit, Unit::Utf8Byte)
            && let Some(text) = &self.text
        {
            let characters = |end: u64| Some(text.get(..end as usize)?.chars().count() as u64);
            citation.target =
                characters(target.start)
                    .zip(characters(target.end))
                    .map(|(start, end)| Span {
                        start,
                        end,
                        unit: Unit::Character,
                    });
        }
        let at = self.part(PartKind::Text, out);
        let delta = Delta::Citation(citation);
        out.push(EventBody::Delta { at, delta });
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

    fn summary(&mut self, index: usize, text: String, out: &mut Vec<EventBody>) {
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
        out.push(EventBody::PartDone {
            at: self.at(),
            snapshot: snapshot.map(Box::new),
        });
        if let Some(open) = &mut self.open {
            open.kind = Kind::Message(None);
            open.part += 1;
        }
        if let Some(text) = &mut self.text {
            text.clear();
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

    /// Expand a complete item. A trailing text part stays open for late citations.
    pub fn item(&mut self, item: Item, out: &mut Vec<EventBody>) {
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
            Content::Text(text) | Content::Refusal(text) => {
                let text = std::mem::take(text);
                if let Some((id, phase)) = head.take() {
                    self.message(message(id, phase, Vec::new()), out);
                }
                self.close_part(None, out);
                if matches!(part.body, Content::Refusal(_)) {
                    self.refusal(text, out);
                } else {
                    self.text(text, Vec::new(), out);
                }
                for citation in std::mem::take(&mut part.citations) {
                    self.citation(citation, out);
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
        // Citations of whole answers count bytes, and clients of a stream need characters.
        track.text.get_or_insert_default();
        track.logprobs.append(&mut candidate.logprobs);
        for item in std::mem::take(&mut candidate.items) {
            track.item(item, out);
        }
        candidate.logprobs = std::mem::take(&mut track.logprobs);
        if track.in_text() {
            for citation in std::mem::take(&mut candidate.grounding) {
                track.citation(citation, out);
            }
        }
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

/// Keep the signature of a decoded reasoning item whose text was already streamed.
pub fn signature(items: Vec<Item>) -> Option<Box<Item>> {
    items.into_iter().find_map(|item| match item.body {
        ItemBody::Reasoning(t) => seal(t.encrypted, t.redacted),
        ItemBody::Message(m) => m.content.into_iter().find_map(|p| match p.body {
            Content::Reasoning(t) => seal(t.encrypted.or(p.signature), t.redacted),
            _ => None,
        }),
        _ => None,
    })
}
