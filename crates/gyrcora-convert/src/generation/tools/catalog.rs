//! The tools in effect after every change that the conversation made to them.
//! Targets declare tools once per request, so changes apply to the whole of it.
use super::builtin;
use crate::generation::Report;
use gyrcora_ir::generation::{
    Content, Field, Input, Item, ItemBody, Tool, ToolClass, ToolKind, ToolName, ToolOutput,
    ToolSelector,
};
use std::collections::HashSet;

pub(super) struct Entry {
    /// Index of the namespace.
    pub space: Option<usize>,
    pub tool: Tool,
    active: bool,
}

/// Namespaces are kept apart from their members, so that a later change can add,
/// replace or remove a single member.
#[derive(Default)]
pub(super) struct Catalog {
    pub spaces: Vec<Tool>,
    entries: Vec<Entry>,
}

impl Catalog {
    /// Take the declarations and their changes out of the request.
    pub fn take(input: &mut Input, report: &mut Report) -> Self {
        let mut catalog = Self::default();
        if let Field::Value(tools) = std::mem::take(&mut input.tools) {
            catalog.extend(tools, false, report);
        }
        let Field::Value(items) = &mut input.items else {
            return catalog;
        };
        let mut changed = false;
        items.retain_mut(|item| {
            match &mut item.body {
                ItemBody::AddTools(tools) => {
                    catalog.extend(std::mem::take(tools), true, report);
                }
                ItemBody::RemoveTools(tools) => {
                    for tool in tools {
                        catalog.select(tool, |entry| entry.active = false);
                    }
                }
                ItemBody::Configuration(update) => {
                    if let Field::Value(tools) = std::mem::take(&mut update.tools) {
                        for entry in &mut catalog.entries {
                            entry.active = false;
                        }
                        catalog.extend(tools, false, report);
                        changed = true;
                    }
                    return true;
                }
                _ => return true,
            }
            changed = true;
            false
        });
        if changed {
            report.loss(
                "items.tools",
                "tool changes within the history apply to the whole request",
            );
        }
        catalog.load(items);
        catalog
    }

    /// Tools that the conversation adds no longer wait for a search to find them.
    fn extend(&mut self, tools: Vec<Tool>, added: bool, report: &mut Report) {
        for mut tool in tools {
            match &mut tool.kind {
                ToolKind::Namespace(members) => {
                    let members = std::mem::take(members);
                    let known = self.spaces.iter().position(|s| s.name == tool.name);
                    let space = known.unwrap_or(self.spaces.len());
                    match known {
                        Some(at) if tool.description.is_some() => self.spaces[at] = tool,
                        Some(_) => {}
                        None => self.spaces.push(tool),
                    }
                    for member in members {
                        self.declare(Some(space), member, added);
                    }
                }
                ToolKind::Reference(selector) => {
                    let found = self.select(selector, |entry| {
                        entry.active = true;
                        if added {
                            entry.tool.defer_loading = None;
                        }
                    });
                    if !found {
                        report.loss("items.tools.reference", "no such tool was declared before");
                    }
                }
                _ => self.declare(None, tool, added),
            }
        }
    }

    /// A tool declared again keeps its place, where the prompt cache expects it.
    fn declare(&mut self, space: Option<usize>, mut tool: Tool, added: bool) {
        // Hosted tools can be declared several times with different settings.
        let hosted = tool.kind.class() == ToolClass::Builtin && builtin::of(&tool).is_none();
        let single = added || !hosted;
        let known = self.entries.iter_mut().find(|entry| {
            single
                && entry.space == space
                && entry.tool.name == tool.name
                && entry.tool.kind.class() == tool.kind.class()
        });
        if added {
            tool.defer_loading = None;
        }
        let new = Entry {
            space,
            tool,
            active: true,
        };
        match known {
            Some(known) => *known = new,
            None => self.entries.push(new),
        }
    }

    fn select(&mut self, selector: &ToolSelector, mut change: impl FnMut(&mut Entry)) -> bool {
        let mut found = false;
        for entry in &mut self.entries {
            let space = entry.space.map(|at| self.spaces[at].name.as_str());
            if matches(selector, space, &entry.tool) {
                change(entry);
                found = true;
            }
        }
        found
    }

    /// Claude clients name the tools that their own search found in its result.
    fn load(&mut self, items: &[Item]) {
        let mut names = HashSet::new();
        for item in items {
            if let ItemBody::ToolResult(result) = &item.body
                && let ToolOutput::Parts(parts) = &result.output
            {
                names.extend(parts.iter().filter_map(|part| match &part.body {
                    Content::ToolReference(name) => Some(name.as_str()),
                    _ => None,
                }));
            }
        }
        if names.is_empty() {
            return;
        }
        for entry in &mut self.entries {
            if names.contains(entry.tool.name.as_str()) {
                entry.tool.defer_loading = None;
            }
        }
    }

    pub fn finish(self) -> (Vec<Tool>, Vec<Entry>) {
        let mut entries = self.entries;
        entries.retain(|entry| entry.active);
        (self.spaces, entries)
    }
}

impl Entry {
    /// The model must not see this tool before a search has found it.
    pub fn waits(&self) -> bool {
        self.tool.defer_loading == Some(true)
    }
}

fn matches(selector: &ToolSelector, space: Option<&str>, tool: &Tool) -> bool {
    let ToolSelector {
        class,
        tool: ToolName { namespace, name },
    } = selector;
    match class {
        Some(ToolClass::Namespace) => space == Some(name.as_str()),
        // A server is no tool of its own, so a plain name never means one.
        None if matches!(tool.kind, ToolKind::Mcp { .. }) => false,
        class => {
            namespace.as_deref() == space
                && *name == tool.name
                && class.is_none_or(|class| class == tool.kind.class())
        }
    }
}
