//! Gives the calls of a reply the names and types that the client declared.
use super::builtin;
use crate::generation::{
    Report,
    stream::{
        fold::{Builder, same},
        native::{Context, Result},
    },
};
use gyrcora_ir::generation::{
    Builtin, Content, EventBody, Execution, Finish, Item, ItemBody, ItemIndex, Json, Output,
    ToolCall, ToolClass, ToolDelta, ToolInput, ToolName, ToolSelector,
};
use std::{collections::HashMap, sync::Arc};

/// Client tools whose name or type on the target's wire is not their own.
#[derive(Clone, Default)]
pub(crate) struct Aliases {
    pub(super) names: Arc<HashMap<String, Alias>>,
}

pub(super) struct Alias {
    pub class: ToolClass,
    pub source: ToolName,
    pub wrap: Wrap,
}

/// How a function on the target's wire carries the input of another type of tool.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Wrap {
    None,
    /// Free text in the `input` argument.
    Text,
    Builtin(Builtin),
}

impl Aliases {
    /// What the client calls a tool that the provider names.
    pub fn source(&self, wire: ToolSelector) -> ToolSelector {
        match self.names.get(&wire.tool.name) {
            Some(alias) if wire.tool.namespace.is_none() => ToolSelector {
                class: Some(alias.class),
                tool: alias.source.clone(),
            },
            _ => wire,
        }
    }

    fn find(&self, call: &ToolCall) -> Option<&Alias> {
        if matches!(call.execution, Execution::Server) || call.tool.namespace.is_some() {
            return None;
        }
        self.names.get(&call.tool.name)
    }

    fn wraps(&self, item: &Item) -> bool {
        matches!(&item.body, ItemBody::ToolCall(call)
            if self.find(call).is_some_and(|alias| alias.wrap != Wrap::None))
    }

    /// Return false if the model did not write what the tool accepts.
    fn call(&self, call: &mut ToolCall) -> bool {
        let Some(alias) = self.find(call) else {
            return true;
        };
        let bytes = match &call.input {
            ToolInput::Arguments(bytes) | ToolInput::Object(Json(bytes)) => &bytes[..],
            ToolInput::Text(text) => text.as_bytes(),
            _ => &[],
        };
        let input = match alias.wrap {
            Wrap::None => None,
            Wrap::Text if matches!(call.input, ToolInput::Text(_)) => None,
            Wrap::Text => match serde_json::from_slice(bytes) {
                Ok(Wrapper { input }) => Some(ToolInput::Text(input)),
                Err(_) => return false,
            },
            Wrap::Builtin(tool) => match builtin::action(tool, bytes) {
                Some(input) => Some(ToolInput::Builtin { tool, input }),
                None => return false,
            },
        };
        call.tool.clone_from(&alias.source);
        if let Some(input) = input {
            call.input = input;
        }
        true
    }

    /// Leave out calls that the client could not run.
    fn item(&self, item: &mut Item) -> bool {
        match &mut item.body {
            ItemBody::ToolCall(call) => self.call(call),
            ItemBody::Message(message) => {
                let count = message.content.len();
                message.content.retain_mut(|part| match &mut part.body {
                    Content::ToolCall(call) => self.call(call),
                    _ => true,
                });
                message.content.len() == count
            }
            _ => true,
        }
    }

    pub fn restore_output(&self, output: &mut Output, report: &mut Report) {
        if self.names.is_empty() {
            return;
        }
        for candidate in &mut output.candidates {
            let mut valid = true;
            candidate.items.retain_mut(|item| {
                let whole = self.item(item);
                valid &= whole;
                whole || matches!(&item.body, ItemBody::Message(m) if !m.content.is_empty())
            });
            if !valid && let Some(finish) = &mut candidate.finish {
                broken(finish, report);
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct Wrapper {
    input: String,
}

/// A call that was cut off by a limit is expected. Any other one must not read as a
/// normal ending.
fn broken(finish: &mut Finish, report: &mut Report) {
    report.loss(
        "tool_call",
        "the model did not finish a call that the client's tool accepts",
    );
    if matches!(
        finish,
        Finish::EndTurn | Finish::ToolCalls | Finish::StopSequence(_)
    ) {
        *finish = Finish::InvalidToolCall;
    }
}

/// The same for a stream. Only calls that a function wraps wait for their whole input.
#[derive(Default)]
pub(crate) struct Restore {
    waiting: Vec<(ItemIndex, Builder)>,
    /// Candidates with a call that was left out.
    broken: Vec<usize>,
    /// Reused between records.
    events: Vec<EventBody>,
}

impl Restore {
    pub fn events(&mut self, events: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        if cx.options.tools.names.is_empty() {
            return Ok(());
        }
        let mut source = std::mem::take(&mut self.events);
        std::mem::swap(&mut source, events);
        for event in source.drain(..) {
            self.event(event, events, cx)?;
        }
        self.events = source;
        Ok(())
    }

    fn event(
        &mut self,
        event: EventBody,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let tools = &cx.options.tools;
        match event {
            EventBody::ItemStarted { at, item } if tools.wraps(&item) => {
                self.waiting.push((at, Builder::new(*item)));
            }
            EventBody::ItemStarted { at, mut item } => {
                tools.item(&mut item);
                out.push(EventBody::ItemStarted { at, item });
            }
            EventBody::ToolDelta { at, part, delta } => {
                match self.waiting.iter_mut().find(|(open, _)| same(open, &at)) {
                    Some((_, call)) => call.tool_delta(delta, cx)?,
                    None => out.push(EventBody::ToolDelta { at, part, delta }),
                }
            }
            EventBody::ItemDone { at, snapshot } => {
                let open = self.waiting.iter().position(|(open, _)| same(open, &at));
                let snapshot = match open.map(|open| self.waiting.swap_remove(open).1) {
                    Some(call) => Some(Box::new(call.finish(snapshot))),
                    None => snapshot,
                };
                let Some(mut item) = snapshot else {
                    out.push(EventBody::ItemDone { at, snapshot });
                    return Ok(());
                };
                if !tools.item(&mut item) {
                    self.broken.push(at.candidate);
                    if !matches!(&item.body, ItemBody::Message(m) if !m.content.is_empty()) {
                        return Ok(());
                    }
                }
                if open.is_some()
                    && let ItemBody::ToolCall(call) = &mut item.body
                    && let ToolInput::Text(text) = &mut call.input
                {
                    let delta = ToolDelta::Text(std::mem::take(text));
                    let copy = || ItemIndex { ..at };
                    out.push(EventBody::ItemStarted { at: copy(), item });
                    out.push(EventBody::ToolDelta {
                        at: copy(),
                        part: None,
                        delta,
                    });
                    out.push(EventBody::ItemDone { at, snapshot: None });
                    return Ok(());
                }
                out.push(EventBody::ItemDone {
                    at,
                    snapshot: Some(item),
                });
            }
            EventBody::CandidateDone {
                candidate,
                mut finish,
            } => {
                if self.broken.contains(&candidate) {
                    broken(&mut finish, &mut cx.report);
                }
                out.push(EventBody::CandidateDone { candidate, finish });
            }
            event => out.push(event),
        }
        Ok(())
    }
}
