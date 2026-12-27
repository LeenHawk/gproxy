//! Gives every client-executed tool one name on the target's wire, and rewrites the
//! declarations, the history and the tool choice to that name in one pass. The reply
//! reads the same table backwards.
use super::{
    builtin,
    catalog::{Catalog, Entry},
    restore::{Alias, Aliases, Wrap},
};
use crate::generation::{
    Report,
    request::{
        controls::json_bytes,
        names,
        tools::{function, wrapped_description, wrapped_schema},
    },
};
use gyrcora_ir::generation::{
    Content, Execution, Field, Input, Item, ItemBody, Tool, ToolCall, ToolChoice, ToolClass,
    ToolInput, ToolKind, ToolName, ToolOutput, ToolResult, ToolSelector,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

struct Bound {
    class: ToolClass,
    source: ToolName,
    wire: String,
    wrap: Wrap,
}

struct Names {
    custom: Wrap,
    target: Dialect,
    bound: Vec<Bound>,
    /// Positions by source name.
    index: HashMap<String, Vec<usize>>,
    taken: HashSet<String>,
}

/// Afterwards the request declares only what the target can: a flat list, or
/// namespaces for Responses. Changes of the tools within the history are gone.
pub(crate) fn lower(
    input: &mut Input,
    target: Dialect,
    function_tools_only: bool,
    report: &mut Report,
) -> Aliases {
    let custom = if function_tools_only || matches!(target, Dialect::Claude | Dialect::Gemini) {
        Wrap::Text
    } else {
        Wrap::None
    };
    let (spaces, entries) = Catalog::take(input, report).finish();
    let mut names = Names {
        custom,
        target,
        bound: Vec::new(),
        index: HashMap::new(),
        taken: entries
            .iter()
            .filter_map(|entry| reserved(target, &entry.tool.kind))
            .map(str::to_owned)
            .collect(),
    };
    names.assign(entries.iter().filter_map(|entry| {
        let wrap = wrap(custom, &entry.tool)?;
        let source = ToolName {
            namespace: entry.space.map(|at| spaces[at].name.clone()),
            name: entry.tool.name.clone(),
        };
        Some((entry.tool.kind.class(), source, wrap))
    }));

    if let Field::Value(items) = &mut input.items {
        // Tools that are no longer declared must not look like one that is.
        let mut unknown: Vec<(ToolClass, ToolName, Wrap)> = Vec::new();
        calls(items, |call| {
            let class = called(call);
            let wrap = match &call.input {
                ToolInput::Text(_) => custom,
                ToolInput::Builtin { tool, .. } => Wrap::Builtin(*tool),
                _ => Wrap::None,
            };
            let new = |(known, source, _): &(ToolClass, ToolName, Wrap)| {
                *known != class
                    || source.name != call.tool.name
                    || source.namespace != call.tool.namespace
            };
            if names.find(Some(class), &call.tool).is_none() && unknown.iter().all(new) {
                unknown.push((class, call.tool.clone(), wrap));
            }
        });
        names.assign(unknown);
        calls(items, |call| {
            if let Some(bound) = names.find(Some(called(call)), &call.tool) {
                call.tool = names.target_name(bound);
            }
            let absent = ToolInput::Text(String::new());
            call.input = match std::mem::replace(&mut call.input, absent) {
                ToolInput::Builtin { tool, input } => {
                    ToolInput::Object(builtin::arguments(tool, input))
                }
                input => input,
            };
        });
        let hosted = hosted(items);
        results(items, |result| {
            let ran = result
                .call_id
                .as_ref()
                .is_some_and(|id| hosted.contains(id));
            match ran {
                // The search belongs to the provider, and only what it found is ours.
                true => {
                    if let ToolOutput::Found(found) = &mut result.output {
                        *found = names.found(found);
                    }
                }
                false => names.result(result, report),
            }
        });
    }

    input.tool_choice = match std::mem::take(&mut input.tool_choice) {
        Field::Value(ToolChoice::Named(tool)) => {
            let mut tools = names.select(tool);
            Field::Value(match tools.len() {
                1 => ToolChoice::Named(tools.remove(0)),
                _ => ToolChoice::Allowed {
                    required: true,
                    tools,
                },
            })
        }
        Field::Value(ToolChoice::Allowed { required, tools }) => {
            Field::Value(ToolChoice::Allowed {
                required,
                tools: tools.into_iter().flat_map(|t| names.select(t)).collect(),
            })
        }
        choice => choice,
    };
    if !entries.is_empty() {
        input.tools = Field::Value(names.declare(spaces, entries, report));
    }
    names.aliases()
}

/// Nothing for tools that the target or the provider runs, which have no name to bind.
fn wrap(custom: Wrap, tool: &Tool) -> Option<Wrap> {
    match tool.kind.class() {
        ToolClass::Function => Some(Wrap::None),
        ToolClass::Custom => Some(custom),
        _ => builtin::of(tool).map(Wrap::Builtin),
    }
}

fn called(call: &ToolCall) -> ToolClass {
    match &call.input {
        ToolInput::Text(_) => ToolClass::Custom,
        ToolInput::Builtin { .. } => ToolClass::Builtin,
        _ => ToolClass::Function,
    }
}

/// Names that the target gives to its own tools.
fn reserved(target: Dialect, tool: &ToolKind) -> Option<&'static str> {
    if target != Dialect::Claude {
        return None;
    }
    Some(match tool {
        ToolKind::WebSearch { .. } => "web_search",
        ToolKind::WebFetch { .. } => "web_fetch",
        ToolKind::CodeExecution { .. } => "code_execution",
        ToolKind::ToolSearch => "tool_search_tool_bm25",
        _ => return None,
    })
}

/// The IDs of calls that the provider ran.
fn hosted(items: &[Item]) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut add = |call: &ToolCall| {
        if matches!(call.execution, Execution::Server) {
            out.extend(call.call_id.clone());
        }
    };
    for item in items {
        match &item.body {
            ItemBody::ToolCall(call) => add(call),
            ItemBody::Message(message) => {
                for part in &message.content {
                    if let Content::ToolCall(call) = &part.body {
                        add(call);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Calls the client ran, wherever they are.
fn calls(items: &mut [Item], mut visit: impl FnMut(&mut ToolCall)) {
    let mut visit = |call: &mut ToolCall| {
        if !matches!(call.execution, Execution::Server) {
            visit(call);
        }
    };
    for item in items {
        match &mut item.body {
            ItemBody::ToolCall(call) => visit(call),
            ItemBody::Message(message) => {
                for part in &mut message.content {
                    if let Content::ToolCall(call) = &mut part.body {
                        visit(call);
                    }
                }
            }
            _ => {}
        }
    }
}

fn results(items: &mut [Item], mut visit: impl FnMut(&mut ToolResult)) {
    for item in items {
        match &mut item.body {
            ItemBody::ToolResult(result) => visit(result),
            ItemBody::Message(message) => {
                for part in &mut message.content {
                    if let Content::ToolResult(result) = &mut part.body {
                        visit(result);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Names {
    /// Only Responses has namespaces of its own.
    fn nested(&self, tool: &ToolName) -> bool {
        self.target == Dialect::OpenAiResponses && tool.namespace.is_some()
    }

    fn assign(&mut self, tools: impl IntoIterator<Item = (ToolClass, ToolName, Wrap)>) {
        let tools: Vec<_> = tools
            .into_iter()
            .map(|(class, source, wrap)| {
                let wire = names::wire(self.target, &source);
                (class, source, wrap, wire)
            })
            .collect();
        // A name belongs to the function that already has it. Otherwise it stays free if
        // several tools want it, so that their order does not decide.
        let mut owners: HashMap<&str, (Option<u8>, usize, usize)> = HashMap::new();
        for (at, (class, source, wrap, wire)) in tools.iter().enumerate() {
            if self.nested(source) {
                continue;
            }
            let own = source.namespace.is_none()
                && *wire == source.name
                && !matches!(wrap, Wrap::Builtin(_));
            let rank = own.then_some(match class {
                ToolClass::Function => 1,
                _ => 2,
            });
            let owner = owners.entry(wire).or_insert((None, at, 0));
            owner.2 += 1;
            if rank.is_some() && (owner.0.is_none() || rank < owner.0) {
                (owner.0, owner.1) = (rank, at);
            }
        }
        let mut wires = Vec::with_capacity(tools.len());
        for (at, (class, source, _, wire)) in tools.iter().enumerate() {
            let owner = owners.get(wire.as_str());
            let own = owner
                .is_none_or(|(rank, owner, count)| *owner == at && (rank.is_some() || *count == 1));
            if self.nested(source) || (own && self.taken.insert(wire.clone())) {
                wires.push(wire.clone());
                continue;
            }
            let space = source.namespace.as_deref().unwrap_or_default();
            let mut seed = format!("{class:?}\0{space}\0{}", source.name);
            loop {
                let wire = names::distinct(self.target, wire, names::fnv(seed.as_bytes()));
                if !owners.contains_key(wire.as_str()) && self.taken.insert(wire.clone()) {
                    wires.push(wire);
                    break;
                }
                seed.push('\0');
            }
        }
        for ((class, source, wrap, _), wire) in tools.into_iter().zip(wires) {
            let at = self.bound.len();
            self.index.entry(source.name.clone()).or_default().push(at);
            self.bound.push(Bound {
                class,
                source,
                wire,
                wrap,
            });
        }
    }

    fn find(&self, class: Option<ToolClass>, tool: &ToolName) -> Option<&Bound> {
        let bound = self
            .index
            .get(&tool.name)?
            .iter()
            .map(|at| &self.bound[*at]);
        let mut bound = bound.filter(|bound| bound.source.namespace == tool.namespace);
        match class {
            Some(class) => bound.find(|bound| bound.class == class),
            None => bound.min_by_key(|bound| bound.class as u8),
        }
    }

    fn target_name(&self, bound: &Bound) -> ToolName {
        ToolName {
            namespace: bound
                .source
                .namespace
                .clone()
                .filter(|_| self.nested(&bound.source)),
            name: bound.wire.clone(),
        }
    }

    /// Selecting a namespace selects its members.
    fn select(&self, selector: ToolSelector) -> Vec<ToolSelector> {
        let selected = |bound: &Bound| ToolSelector {
            class: Some(match bound.wrap {
                Wrap::None => bound.class,
                _ => ToolClass::Function,
            }),
            tool: self.target_name(bound),
        };
        if selector.class == Some(ToolClass::Namespace) {
            let space = Some(&selector.tool.name);
            let members = self.bound.iter();
            let members = members.filter(|bound| bound.source.namespace.as_ref() == space);
            let members: Vec<_> = members.map(selected).collect();
            return match members.is_empty() {
                true => vec![selector],
                false => members,
            };
        }
        match self.find(selector.class, &selector.tool) {
            Some(bound) => vec![selected(bound)],
            None => vec![selector],
        }
    }

    fn found(&self, found: &mut Vec<ToolSelector>) -> Vec<ToolSelector> {
        let found = std::mem::take(found).into_iter();
        found.flat_map(|tool| self.select(tool)).collect()
    }

    fn result(&self, result: &mut ToolResult, report: &mut Report) {
        if let Some(tool) = &mut result.tool
            && let Some(bound) = self.find(None, tool)
        {
            *tool = self.target_name(bound);
        }
        match &mut result.output {
            ToolOutput::Found(found) => {
                let names = self.found(found).into_iter();
                let names: Vec<Value> = names
                    .map(|ToolSelector { tool, .. }| match tool.namespace {
                        Some(space) => json!({ "namespace": space, "name": tool.name }),
                        None => tool.name.into(),
                    })
                    .collect();
                result.output = ToolOutput::Json(json_bytes(&json!({ "tools": names })));
            }
            ToolOutput::Parts(parts) if self.target != Dialect::Claude => {
                for part in parts {
                    if let Content::ToolReference(name) = &part.body {
                        let source = ToolName {
                            namespace: None,
                            name: name.clone(),
                        };
                        let bound = self.find(None, &source);
                        let name = bound.map_or(source.name, |bound| bound.wire.clone());
                        part.body = Content::Text(name);
                        report.loss(
                            "items.tool_reference",
                            "the tool that a search found is named in plain text",
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn declare(
        &self,
        mut spaces: Vec<Tool>,
        entries: Vec<Entry>,
        report: &mut Report,
    ) -> Vec<Tool> {
        // Without the client's search nothing would ever load a deferred tool. The
        // target's own search needs them declared.
        let has = |test: fn(&ToolKind) -> bool| entries.iter().any(|e| test(&e.tool.kind));
        let hide = has(|kind| matches!(kind, ToolKind::Discovery { .. }))
            && !has(|kind| matches!(kind, ToolKind::ToolSearch));
        let mut out: Vec<Tool> = Vec::with_capacity(entries.len());
        let mut places = vec![None; spaces.len()];
        for entry in entries {
            if hide && entry.waits() {
                report.loss(
                    "tools.defer_loading",
                    "deferred tools are declared once the client's search has found them",
                );
                continue;
            }
            let Entry {
                space, mut tool, ..
            } = entry;
            let ours = wrap(self.custom, &tool).is_some();
            let source = ToolName {
                namespace: space.map(|at| spaces[at].name.clone()),
                name: std::mem::take(&mut tool.name),
            };
            let bound = match ours {
                true => self.find(Some(tool.kind.class()), &source),
                false => None,
            };
            let nested = self.nested(&source);
            tool.name = match bound {
                Some(bound) => {
                    if bound.source.namespace.is_none() && bound.wire != bound.source.name {
                        report.loss("tools.name", "tool name rewritten to fit the target");
                    }
                    bound.wire.clone()
                }
                None => source.name,
            };
            match bound.map_or(Wrap::None, |bound| bound.wrap) {
                Wrap::None => {}
                Wrap::Text => {
                    report.loss(
                        "tools.custom",
                        "free-text tool declared as a function with one `input` string",
                    );
                    tool.description = Some(wrapped_description(&tool));
                    tool.kind = function(Some(wrapped_schema()), Field::Absent);
                }
                Wrap::Builtin(kind) => {
                    report.loss(
                        "tools.builtin",
                        "the client's built-in tool is declared as a function",
                    );
                    builtin::declare(kind, &mut tool);
                }
            }
            let Some(at) = space else {
                out.push(tool);
                continue;
            };
            if nested {
                let place = *places[at].get_or_insert_with(|| {
                    out.push(Tool {
                        name: spaces[at].name.clone(),
                        description: spaces[at].description.take(),
                        kind: ToolKind::Namespace(Vec::new()),
                        execution: Execution::Client,
                        cache_control: None,
                        defer_loading: None,
                    });
                    out.len() - 1
                });
                if let ToolKind::Namespace(members) = &mut out[place].kind {
                    members.push(tool);
                }
                continue;
            }
            report.loss("tools.namespace", "members declared as separate tools");
            // The members refer to what the namespace description explains.
            if let Some(outer) = spaces[at].description.as_ref().filter(|d| !d.is_empty()) {
                tool.description = Some(match tool.description.take() {
                    Some(inner) => format!("{outer}\n{inner}"),
                    None => outer.clone(),
                });
            }
            out.push(tool);
        }
        out
    }

    fn aliases(self) -> Aliases {
        let mut out = HashMap::new();
        for bound in self.bound {
            let nested =
                self.target == Dialect::OpenAiResponses && bound.source.namespace.is_some();
            let same = bound.source.namespace.is_none() && bound.wire == bound.source.name;
            if nested || (same && bound.wrap == Wrap::None) {
                continue;
            }
            let Bound {
                class,
                source,
                wire,
                wrap,
            } = bound;
            let alias = Alias {
                class,
                source,
                wrap,
            };
            out.insert(wire, alias);
        }
        Aliases { names: out.into() }
    }
}
