//! Serialize parallel items for clients whose content blocks cannot overlap.
use super::{
    fold::same,
    native::{Context, Result},
};
use gyrcora_ir::generation::{Delta, EventBody, ItemIndex, ToolDelta};

/// The oldest open item of each candidate streams directly. Later ones wait.
#[derive(Default)]
pub struct Order {
    items: Vec<Slot>,
}

struct Slot {
    at: ItemIndex,
    waiting: Vec<EventBody>,
    done: bool,
}

impl Order {
    /// Append the events that can be written now.
    pub fn push(
        &mut self,
        event: EventBody,
        ready: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let Some(at) = item(&event) else {
            ready.push(event);
            return Ok(());
        };
        let slot = match self.items.iter().position(|s| same(&s.at, at)) {
            Some(slot) => slot,
            // Citations can follow an item that has ended.
            None if is_citation(&event) => {
                ready.push(event);
                return Ok(());
            }
            None => {
                self.items.push(Slot {
                    at: ItemIndex { ..*at },
                    waiting: Vec::new(),
                    done: false,
                });
                self.items.len() - 1
            }
        };
        let candidate = at.candidate;
        let done = matches!(event, EventBody::ItemDone { .. });
        if self.items[..slot]
            .iter()
            .any(|s| s.at.candidate == candidate)
        {
            cx.hold(size(&event))?;
            self.items[slot].waiting.push(event);
            self.items[slot].done |= done;
            return Ok(());
        }
        ready.push(event);
        if done {
            self.items.remove(slot);
            while let Some(next) = self.items.iter().position(|s| s.at.candidate == candidate) {
                ready.append(&mut self.items[next].waiting);
                if !self.items[next].done {
                    break;
                }
                self.items.remove(next);
            }
        }
        Ok(())
    }
}

fn is_citation(event: &EventBody) -> bool {
    matches!(
        event,
        EventBody::Delta {
            delta: Delta::Citation(_),
            ..
        }
    )
}

fn item(event: &EventBody) -> Option<&ItemIndex> {
    match event {
        EventBody::ItemStarted { at, .. }
        | EventBody::ToolDelta { at, .. }
        | EventBody::ItemDone { at, .. } => Some(at),
        EventBody::PartStarted { at, .. }
        | EventBody::Delta { at, .. }
        | EventBody::PartDone { at, .. } => Some(&at.item),
        _ => None,
    }
}

fn size(event: &EventBody) -> usize {
    match event {
        EventBody::Delta {
            delta:
                Delta::Text { text, .. }
                | Delta::Refusal(text)
                | Delta::Reasoning(text)
                | Delta::Summary { text, .. },
            ..
        }
        | EventBody::ToolDelta {
            delta: ToolDelta::Text(text),
            ..
        } => text.len(),
        EventBody::ToolDelta {
            delta: ToolDelta::Arguments(json),
            ..
        } => json.len(),
        _ => 0,
    }
}
