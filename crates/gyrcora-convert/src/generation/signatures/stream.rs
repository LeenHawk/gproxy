use super::outgoing::{Around, Writer};
use crate::generation::stream::{
    fold::{Builder, same},
    native::{Context, Result},
    track,
};
use gyrcora_ir::generation::*;
use gyrcora_protocol::Dialect::{Claude, Gemini, OpenAiResponses};
use std::sync::Arc;

/// Seals the credentials of a stream before its client encoder sees them.
pub(in crate::generation) struct Guard {
    writer: Option<Arc<Writer>>,
    /// The upstream can sign a call after it has started.
    signs_calls: bool,
    signs_text: bool,
    open: Vec<(ItemIndex, Open)>,
    /// Bytes of finished text, by candidate.
    starts: Vec<(usize, usize)>,
    waiting: Vec<(usize, Item)>,
    added: usize,
}

enum Open {
    Thought {
        id: Option<String>,
        raw: Vec<String>,
        summary: Vec<(usize, String)>,
        summarized: Option<bool>,
    },
    Call {
        builder: Box<Builder>,
        held: bool,
    },
    Message {
        text: String,
        after: Vec<Item>,
    },
}

impl Guard {
    pub fn new(cx: &Context) -> Self {
        Self {
            writer: Writer::new(cx.client, cx.upstream, &cx.options, &cx.report).map(Arc::new),
            signs_calls: !matches!(cx.upstream, Claude | OpenAiResponses),
            signs_text: cx.upstream == Gemini,
            open: Vec::new(),
            starts: Vec::new(),
            waiting: Vec::new(),
            added: 0,
        }
    }

    pub fn event(
        &mut self,
        event: EventBody,
        cx: &mut Context,
        out: &mut Vec<EventBody>,
    ) -> Result<()> {
        let Some(writer) = self.writer.clone() else {
            out.push(event);
            return Ok(());
        };
        match event {
            EventBody::ItemStarted { at, mut item } => {
                self.follow(at.candidate, out);
                let head = match &item.body {
                    ItemBody::ToolCall(call) => Some(track::tool_head(&item, call)),
                    _ => None,
                };
                let open = match &mut item.body {
                    ItemBody::Reasoning(_) => Open::Thought {
                        id: item.id.clone(),
                        raw: Vec::new(),
                        summary: Vec::new(),
                        summarized: None,
                    },
                    ItemBody::Message(_) if self.signs_text => Open::Message {
                        text: String::new(),
                        after: Vec::new(),
                    },
                    ItemBody::ToolCall(call)
                        if self.signs_calls
                            && let Some(head) = head =>
                    {
                        let candidate = at.candidate;
                        let held = writer.apart()
                            && (call.signature.is_some()
                                || self.open.iter().any(|(open, item)| {
                                    open.candidate == candidate
                                        && matches!(item, Open::Call { held: true, .. })
                                }));
                        call.signature = None;
                        let builder = Box::new(Builder::new(head));
                        self.open.push((copy(&at), Open::Call { builder, held }));
                        if !held {
                            out.push(EventBody::ItemStarted { at, item });
                        }
                        return Ok(());
                    }
                    _ => {
                        out.push(EventBody::ItemStarted { at, item });
                        return Ok(());
                    }
                };
                self.open.push((copy(&at), open));
                out.push(EventBody::ItemStarted { at, item });
            }
            EventBody::Delta { at, delta } => {
                match (self.find(&at.item), &delta) {
                    (
                        Some(Open::Thought {
                            raw, summarized, ..
                        }),
                        Delta::Reasoning(piece),
                    ) => {
                        cx.hold(piece.len())?;
                        summarized.get_or_insert(false);
                        match raw.get_mut(at.part) {
                            Some(all) => all.push_str(piece),
                            None => raw.push(piece.clone()),
                        }
                    }
                    (
                        Some(Open::Thought {
                            summary,
                            summarized,
                            ..
                        }),
                        Delta::Summary { index, text },
                    ) => {
                        cx.hold(text.len())?;
                        summarized.get_or_insert(true);
                        match summary.last_mut() {
                            Some((last, all)) if last == index => all.push_str(text),
                            _ => summary.push((*index, text.clone())),
                        }
                    }
                    (Some(Open::Message { text: all, .. }), Delta::Text { text, .. }) => {
                        cx.hold(text.len())?;
                        all.push_str(text);
                    }
                    _ => {}
                }
                out.push(EventBody::Delta { at, delta });
            }
            EventBody::ToolDelta { at, part, delta } => {
                if let Some(Open::Call { builder, held }) = self.find(&at) {
                    let held = *held;
                    match &delta {
                        ToolDelta::Arguments(json) => {
                            builder.tool_delta(ToolDelta::Arguments(json.clone()), cx)?;
                        }
                        ToolDelta::Text(text) => {
                            builder.tool_delta(ToolDelta::Text(text.clone()), cx)?;
                        }
                        _ => {}
                    }
                    if held {
                        return Ok(());
                    }
                }
                out.push(EventBody::ToolDelta { at, part, delta });
            }
            EventBody::PartDone { at, mut snapshot } => {
                let start = self.start(at.item.candidate);
                let begin = *start;
                if let Some(Open::Message { text, after }) = self.find(&at.item) {
                    let length = text.len();
                    let mut carrier = None;
                    if let Some(snapshot) = &mut snapshot
                        && snapshot.signature.is_some()
                    {
                        let mut part = track::part(Content::Text(std::mem::take(text)));
                        part.signature = snapshot.signature.take();
                        carrier = writer.part(&mut part, begin);
                        snapshot.signature = part.signature;
                    }
                    text.clear();
                    if cx.client == Claude {
                        let candidate = at.item.candidate;
                        self.waiting.extend(carrier.map(|item| (candidate, item)));
                    } else {
                        after.extend(carrier);
                    }
                    *self.start(at.item.candidate) += length;
                }
                out.push(EventBody::PartDone { at, snapshot });
            }
            EventBody::ItemDone { at, snapshot } => self.done(&writer, at, snapshot, out),
            EventBody::CandidateDone { candidate, finish } => {
                let count = self.waiting.len();
                self.waiting.retain(|(waiting, _)| *waiting != candidate);
                writer.late(self.waiting.len() < count);
                out.push(EventBody::CandidateDone { candidate, finish });
            }
            event => out.push(event),
        }
        Ok(())
    }

    fn done(
        &mut self,
        writer: &Writer,
        at: ItemIndex,
        mut snapshot: Option<Box<Item>>,
        out: &mut Vec<EventBody>,
    ) {
        let candidate = at.candidate;
        let open = self.open.iter().position(|(open, _)| same(open, &at));
        match open.map(|n| self.open.remove(n).1) {
            Some(Open::Thought {
                id,
                raw,
                summary,
                summarized,
            }) => {
                if let Some(item) = &mut snapshot
                    && let ItemBody::Reasoning(seal) = &mut item.body
                {
                    // Responses clients see both forms and return both.
                    let summarized = match writer.both() {
                        true => raw.is_empty(),
                        false => summarized.unwrap_or(false),
                    };
                    let mut thought = Thought {
                        text: raw,
                        summary: summary.into_iter().map(|(_, text)| text).collect(),
                        encrypted: seal.encrypted.take(),
                        redacted: seal.redacted.take(),
                    };
                    writer.thought(&id.or(item.id.take()), &mut thought, summarized);
                    seal.encrypted = thought.encrypted;
                    seal.redacted = thought.redacted;
                }
                out.push(EventBody::ItemDone { at, snapshot });
            }
            Some(Open::Call { builder, held }) => {
                let mut item = builder.finish(snapshot);
                let carrier = match &mut item.body {
                    ItemBody::ToolCall(call) => writer.call(call),
                    _ => None,
                };
                if !held {
                    let snapshot = match &item.body {
                        ItemBody::ToolCall(call) if call.signature.is_some() => {
                            Some(Box::new(track::tool_head(&item, call)))
                        }
                        _ => None,
                    };
                    out.push(EventBody::ItemDone { at, snapshot });
                    self.add(candidate, carrier, out);
                    return;
                }
                self.add(candidate, carrier, out);
                let delta = match &mut item.body {
                    ItemBody::ToolCall(call) => match &mut call.input {
                        ToolInput::Text(text) => ToolDelta::Text(std::mem::take(text)),
                        ToolInput::Arguments(json) | ToolInput::Object(Json(json)) => {
                            ToolDelta::Arguments(std::mem::take(json))
                        }
                        _ => return,
                    },
                    _ => return,
                };
                out.push(EventBody::ItemStarted {
                    at: copy(&at),
                    item: Box::new(item),
                });
                out.push(EventBody::ToolDelta {
                    at: copy(&at),
                    part: None,
                    delta,
                });
                out.push(EventBody::ItemDone { at, snapshot: None });
            }
            Some(Open::Message { after, .. }) => {
                out.push(EventBody::ItemDone { at, snapshot });
                self.add(candidate, after, out);
            }
            None => {
                let Some(item) = snapshot else {
                    out.push(EventBody::ItemDone { at, snapshot: None });
                    return;
                };
                // Items without a start arrive whole here, others were not of interest.
                self.follow(candidate, out);
                let mut around = Around::default();
                let item = writer.item(*item, self.start(candidate), &mut around);
                self.add(candidate, around.before, out);
                out.push(EventBody::ItemDone {
                    at,
                    snapshot: Some(Box::new(item)),
                });
                self.add(candidate, around.after, out);
                let later = around.later.into_iter().map(|item| (candidate, item));
                self.waiting.extend(later);
            }
        }
    }

    fn find(&mut self, at: &ItemIndex) -> Option<&mut Open> {
        let open = self.open.iter_mut().find(|(open, _)| same(open, at));
        open.map(|(_, open)| open)
    }

    fn start(&mut self, candidate: usize) -> &mut usize {
        let at = self.starts.iter().position(|(c, _)| *c == candidate);
        let at = at.unwrap_or_else(|| {
            self.starts.push((candidate, 0));
            self.starts.len() - 1
        });
        &mut self.starts[at].1
    }

    /// Something follows the signed text, so its carrier can be written.
    fn follow(&mut self, candidate: usize, out: &mut Vec<EventBody>) {
        let waiting = std::mem::take(&mut self.waiting);
        let (ready, waiting) = waiting.into_iter().partition(|(c, _)| *c == candidate);
        self.waiting = waiting;
        let ready: Vec<_> = ready;
        self.add(candidate, ready.into_iter().map(|(_, item)| item), out);
    }

    /// Decoders count items from zero, so numbers from the other end stay free.
    fn add(
        &mut self,
        candidate: usize,
        items: impl IntoIterator<Item = Item>,
        out: &mut Vec<EventBody>,
    ) {
        for item in items {
            out.push(EventBody::ItemDone {
                at: ItemIndex {
                    candidate,
                    item: usize::MAX - self.added,
                },
                snapshot: Some(Box::new(item)),
            });
            self.added += 1;
        }
    }
}

fn copy(at: &ItemIndex) -> ItemIndex {
    ItemIndex { ..*at }
}
