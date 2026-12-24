//! Conversation history between native message lists and ordered IR items.
use super::{
    Result,
    controls::{lose, open_json, text, unseal},
    fields::value,
    names,
};
use crate::generation::{Report, error};
use gpmux_ir::generation::{
    CacheControl, Content, Execution, Field, Item, ItemBody, Message, Part, Reasoning, Role,
    Sealed, Thought, Tool, ToolCall, ToolInput, ToolOutput, ToolResult,
};
use gpmux_protocol::Dialect;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) fn item(body: ItemBody) -> Item {
    Item {
        id: None,
        status: None,
        body,
    }
}

pub(crate) fn message(role: Role, content: Vec<Part>) -> Message {
    Message {
        role,
        name: None,
        phase: None,
        content,
    }
}

/// Splits one native message into items. Neighboring content parts share a message;
/// reasoning, calls and results become items of their own, in source order.
pub(crate) struct Turn<'a> {
    items: &'a mut Vec<Item>,
    role: fn() -> Role,
    name: Option<String>,
    parts: Vec<Part>,
}

impl<'a> Turn<'a> {
    pub fn new(items: &'a mut Vec<Item>, role: fn() -> Role, name: Option<String>) -> Self {
        Self {
            items,
            role,
            name,
            parts: Vec::new(),
        }
    }

    pub fn part(&mut self, part: Part) {
        self.parts.push(part);
    }

    pub fn item(&mut self, body: ItemBody) {
        self.close();
        self.items.push(item(body));
    }

    pub fn close(&mut self) {
        if self.parts.is_empty() {
            return;
        }
        let mut message = message((self.role)(), std::mem::take(&mut self.parts));
        message.name = self.name.clone();
        self.items.push(item(ItemBody::Message(message)));
    }
}

/// A result has no cache mark of its own, so the mark moves to the end of its content.
pub(crate) fn mark_output(output: ToolOutput, cache: Option<CacheControl>) -> ToolOutput {
    let Some(cache) = cache else { return output };
    let mut parts = match output {
        ToolOutput::Parts(parts) => parts,
        ToolOutput::Text(value) => vec![text(value)],
        other => return other,
    };
    match parts.last_mut() {
        Some(last) => last.cache_control = Some(cache),
        None => {
            let mut empty = text("");
            empty.cache_control = Some(cache);
            parts.push(empty);
        }
    }
    ToolOutput::Parts(parts)
}

/// History as message-based targets need it: every call and result is an entry of its
/// own with an ID and a wire name.
pub(crate) enum Entry {
    Message(Message),
    Thought(Option<String>, Thought),
    Call(Call),
    Result(Reply),
    Compaction {
        summary: Option<String>,
        encrypted: String,
    },
    CompactionTrigger,
}

pub(crate) struct Call {
    pub id: String,
    pub name: String,
    pub namespace: Option<String>,
    pub server: bool,
    pub input: ToolInput,
    pub signature: Option<Sealed>,
}

pub(crate) struct Reply {
    pub id: String,
    pub name: String,
    pub server: bool,
    /// The call carried free text, so OpenAI expects the matching result type.
    pub custom: bool,
    pub is_error: Option<bool>,
    pub output: ToolOutput,
    pub signature: Option<Sealed>,
}

enum Change {
    Add(Vec<Tool>),
    Remove(Vec<String>),
    Replace(Vec<Tool>),
}

pub(crate) struct History {
    /// Instructions that apply to the whole request.
    pub system: Vec<Part>,
    pub entries: Vec<Entry>,
    /// The last reasoning change in the history. Targets apply controls per request.
    pub reasoning: Option<Reasoning>,
    changes: Vec<Change>,
}

impl History {
    pub fn new(
        dialect: Dialect,
        instructions: Field<Vec<Message>>,
        items: Field<Vec<Item>>,
        report: &mut Report,
    ) -> Result<Self> {
        let mut history = Self {
            system: Vec::new(),
            entries: Vec::new(),
            reasoning: None,
            changes: Vec::new(),
        };
        for message in value(instructions).into_iter().flatten() {
            let mut parts = adapt(dialect, message.content, report);
            history.system.append(&mut parts);
        }
        // Only instructions before the conversation may move to the system field.
        // Later ones must not affect the turns before them.
        let mut leading = matches!(dialect, Dialect::Claude | Dialect::Gemini);
        let mut calls = Calls::new(dialect);
        for item in value(items).into_iter().flatten() {
            let Item {
                id,
                status: _,
                body,
            } = item;
            match body {
                ItemBody::Message(message) => {
                    leading &= matches!(message.role, Role::System | Role::Developer);
                    if leading {
                        history
                            .system
                            .extend(adapt(dialect, message.content, report));
                    } else {
                        history.message(message, &mut calls, dialect, report)?;
                    }
                    continue;
                }
                ItemBody::Reasoning(thought) => history.entries.push(Entry::Thought(id, thought)),
                ItemBody::ToolCall(call) => history.entries.push(calls.call(call, report)),
                ItemBody::ToolResult(result) => {
                    history.entries.push(calls.result(result, dialect, report)?);
                }
                ItemBody::Compaction { summary, encrypted } => {
                    history.compaction(summary, encrypted, dialect, report)?;
                }
                ItemBody::CompactionTrigger if dialect == Dialect::OpenAiResponses => {
                    history.entries.push(Entry::CompactionTrigger);
                }
                ItemBody::CompactionTrigger => {
                    return Err(error("items", "target cannot compact on demand"));
                }
                ItemBody::Reference(_) => {
                    return Err(error(
                        "items.reference",
                        "the referenced item is held upstream and must be expanded first",
                    ));
                }
                ItemBody::Configuration(update) => {
                    lose(
                        is_value(&update.output),
                        "items.configuration.output",
                        "target has no output change within the history",
                        report,
                    );
                    if let Some(reasoning) = value(update.reasoning) {
                        report.loss(
                            "items.configuration.reasoning",
                            "the last change applies to the whole request",
                        );
                        history.reasoning = Some(reasoning);
                    }
                    if let Some(tools) = value(update.tools) {
                        history.changes.push(Change::Replace(tools));
                    }
                }
                ItemBody::AddTools(tools) => history.changes.push(Change::Add(tools)),
                ItemBody::RemoveTools(names) => history.changes.push(Change::Remove(names)),
                ItemBody::AgentMessage { .. }
                | ItemBody::AgentCall { .. }
                | ItemBody::AgentResult { .. } => {
                    return Err(error(
                        "items.agent",
                        "multi-agent history cannot be converted",
                    ));
                }
            }
            leading = false;
        }
        // Claude and Gemini require a message. A request with only instructions has none.
        if leading && !history.system.is_empty() {
            report.loss(
                "instructions",
                "sent as the user message of an empty conversation",
            );
            let parts = std::mem::take(&mut history.system);
            history
                .entries
                .push(Entry::Message(message(Role::User, parts)));
        }
        if dialect != Dialect::OpenAiResponses {
            history.entries = follow_calls(history.entries, report);
        }
        Ok(history)
    }

    /// Applies tool changes from the history to the request's declarations.
    pub fn tools(&mut self, tools: Field<Vec<Tool>>, report: &mut Report) -> Vec<Tool> {
        let mut tools = value(tools).unwrap_or_default();
        lose(
            !self.changes.is_empty(),
            "items.tools",
            "tool changes within the history apply to the whole request",
            report,
        );
        for change in self.changes.drain(..) {
            match change {
                Change::Replace(new) => tools = new,
                Change::Remove(names) => tools.retain(|tool| !names.contains(&tool.name)),
                Change::Add(new) => {
                    tools.retain(|old| {
                        new.iter().all(|tool| {
                            tool.name != old.name
                                || std::mem::discriminant(&tool.kind)
                                    != std::mem::discriminant(&old.kind)
                        })
                    });
                    tools.extend(new);
                }
            }
        }
        tools
    }

    /// Calls and results nested in a message are entries too.
    fn message(
        &mut self,
        message: Message,
        calls: &mut Calls,
        dialect: Dialect,
        report: &mut Report,
    ) -> Result<()> {
        let Message {
            role,
            name,
            phase,
            content,
        } = message;
        let mut parts = Vec::with_capacity(content.len());
        let mut nested = Vec::new();
        // Text before a nested entry stays before it.
        let flush = |parts: &mut Vec<Part>, entries: &mut Vec<Entry>| {
            if !parts.is_empty() {
                entries.push(Entry::Message(Message {
                    role: copy(&role),
                    name: name.clone(),
                    phase: phase.clone(),
                    content: std::mem::take(parts),
                }));
            }
        };
        for part in content {
            let entry = match part.body {
                Content::Reasoning(mut thought) => {
                    thought.encrypted = thought.encrypted.or(part.signature);
                    Entry::Thought(None, thought)
                }
                Content::ToolCall(mut call) => {
                    call.signature = call.signature.or(part.signature);
                    calls.call(call, report)
                }
                Content::ToolResult(mut result) => {
                    result.signature = result.signature.or(part.signature);
                    result.output = mark_output(result.output, part.cache_control);
                    calls.result(result, dialect, report)?
                }
                _ => {
                    parts.push(part);
                    continue;
                }
            };
            flush(&mut parts, &mut nested);
            nested.push(entry);
        }
        flush(&mut parts, &mut nested);
        for entry in nested {
            let entry = match entry {
                Entry::Message(mut message) => {
                    message.content = adapt(dialect, message.content, report);
                    if message.content.is_empty() {
                        continue;
                    }
                    Entry::Message(message)
                }
                entry => entry,
            };
            self.entries.push(entry);
        }
        Ok(())
    }

    /// A readable summary replaces everything before it, as it did at its source.
    fn compaction(
        &mut self,
        summary: Option<String>,
        encrypted: Option<Sealed>,
        dialect: Dialect,
        report: &mut Report,
    ) -> Result<()> {
        if let Some(encrypted) = unseal(encrypted, dialect) {
            self.entries.push(Entry::Compaction { summary, encrypted });
            return Ok(());
        }
        let summary = summary.ok_or_else(|| {
            error(
                "items.compaction",
                "encrypted history can only be read by the upstream that wrote it",
            )
        })?;
        report.loss("items.compaction", "summary converted to a user message");
        self.entries.clear();
        self.entries
            .push(Entry::Message(message(Role::User, vec![text(summary)])));
        Ok(())
    }
}

fn is_value<T>(field: &Field<T>) -> bool {
    matches!(field, Field::Value(_))
}

fn copy(role: &Role) -> Role {
    match role {
        Role::System => Role::System,
        Role::Developer => Role::Developer,
        Role::User => Role::User,
        Role::Assistant => Role::Assistant,
        Role::Tool => Role::Tool,
        Role::Function => Role::Function,
    }
}

struct Pair {
    id: String,
    /// The name the source used, for results that only carry a name.
    source_name: String,
    name: String,
    server: bool,
    custom: bool,
    answered: bool,
}

/// Pairs results with calls. Missing IDs are numbered by position, so a longer history
/// keeps the same IDs and the upstream's prompt cache still matches.
struct Calls {
    dialect: Dialect,
    pairs: Vec<Pair>,
    by_id: HashMap<String, usize>,
    used: HashSet<String>,
}

impl Calls {
    fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            pairs: Vec::new(),
            by_id: HashMap::new(),
            used: HashSet::new(),
        }
    }

    fn call(&mut self, call: ToolCall, report: &mut Report) -> Entry {
        let ToolCall {
            call_id,
            tool,
            execution,
            input,
            signature,
        } = call;
        let index = self.pairs.len();
        let source = call_id.filter(|id| !id.is_empty());
        let mut id = match &source {
            Some(id) => names::call_id(self.dialect, id.clone()),
            None => format!("call_{index}"),
        };
        if !self.used.insert(id.clone()) {
            id = names::call_id(self.dialect, format!("{id}_{index}"));
            self.used.insert(id.clone());
        }
        let name = names::wire(self.dialect, &tool);
        lose(
            name != tool.name,
            "tools.name",
            "tool name rewritten to fit the target",
            report,
        );
        if let Some(source) = source {
            self.by_id.insert(source, index);
        }
        let server = matches!(execution, Execution::Server);
        self.pairs.push(Pair {
            id: id.clone(),
            source_name: tool.name.clone(),
            name: name.clone(),
            server,
            custom: matches!(input, ToolInput::Text(_)),
            answered: false,
        });
        Entry::Call(Call {
            id,
            name,
            namespace: tool.namespace,
            server,
            input,
            signature,
        })
    }

    fn result(
        &mut self,
        result: ToolResult,
        dialect: Dialect,
        report: &mut Report,
    ) -> Result<Entry> {
        let ToolResult {
            call_id,
            tool,
            is_error,
            output,
            signature,
        } = result;
        let call_id = call_id.filter(|id| !id.is_empty());
        // Without an ID, results answer the calls of that name in order.
        let pair = match &call_id {
            Some(id) => self.by_id.get(id).copied(),
            None => tool.as_ref().and_then(|tool| {
                self.pairs
                    .iter()
                    .position(|pair| !pair.answered && pair.source_name == tool.name)
            }),
        };
        if let Some(index) = pair {
            let pair = &mut self.pairs[index];
            pair.answered = true;
            return Ok(Entry::Result(Reply {
                id: pair.id.clone(),
                name: pair.name.clone(),
                server: pair.server,
                custom: pair.custom,
                is_error,
                output,
                signature,
            }));
        }
        // The call may be in history the target already holds. Gemini needs its name.
        let id = call_id
            .ok_or_else(|| error("items.tool_result", "no matching call for this tool result"))?;
        let name = tool.map(|tool| names::wire(dialect, &tool));
        if name.is_none() && dialect == Dialect::Gemini {
            return Err(error(
                "items.tool_result.name",
                format!("the call {id} is not in the history, so its tool name is unknown"),
            ));
        }
        lose(
            dialect != Dialect::OpenAiResponses,
            "items.tool_result",
            "the matching call is not in the history",
            report,
        );
        Ok(Entry::Result(Reply {
            id: names::call_id(dialect, id),
            name: name.unwrap_or_default(),
            server: false,
            custom: false,
            is_error,
            output,
            signature,
        }))
    }
}

/// Message-based targets require results right after the turn that made the calls.
fn follow_calls(entries: Vec<Entry>, report: &mut Report) -> Vec<Entry> {
    let mut results = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if let Entry::Result(result) = entry {
            results.entry(result.id.clone()).or_insert(index);
        }
    }
    if results.is_empty() {
        return entries;
    }
    let mut slots: Vec<_> = entries.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(slots.len());
    let mut open: Vec<String> = Vec::new();
    let mut moved = false;
    for index in 0..slots.len() {
        let model = match &slots[index] {
            None => continue,
            Some(Entry::Message(message)) => matches!(message.role, Role::Assistant),
            Some(Entry::Thought(..) | Entry::Call(_)) => true,
            // A server-executed result belongs to the model's own turn.
            Some(Entry::Result(result)) => result.server,
            Some(Entry::Compaction { .. } | Entry::CompactionTrigger) => false,
        };
        if !model {
            let count = open.len();
            for id in open.drain(..) {
                let Some(position) = results.remove(&id) else {
                    continue;
                };
                moved |= position >= index + count;
                out.extend(slots[position].take());
            }
        }
        let Some(entry) = slots[index].take() else {
            continue;
        };
        if let Entry::Call(call) = &entry
            && !call.server
        {
            open.push(call.id.clone());
        }
        out.push(entry);
    }
    lose(
        moved,
        "items.tool_result",
        "results moved next to the calls they answer",
        report,
    );
    out
}

/// Tool arguments as JSON text. Invalid arguments stay exactly as the model wrote them.
pub(crate) fn arguments_text(input: ToolInput) -> Result<String> {
    let bytes = match input {
        ToolInput::Arguments(bytes) | ToolInput::Object(gpmux_ir::generation::Json(bytes)) => bytes,
        other => return Ok(structured(other).to_string()),
    };
    if bytes.is_empty() {
        return Ok("{}".into());
    }
    String::from_utf8(bytes.into())
        .map_err(|_| error("items.tool_call.arguments", "arguments are not UTF-8"))
}

/// Tool arguments as an object. Invalid arguments cannot be repaired without guessing.
pub(crate) fn arguments_object(call_id: &str, input: ToolInput) -> Result<Value> {
    let json = match input {
        ToolInput::Arguments(bytes) => gpmux_ir::generation::Json(bytes),
        ToolInput::Object(json) => json,
        other => return Ok(structured(other)),
    };
    // OpenAI clients send an empty string for a call without arguments.
    if json.0.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match open_json(&json, "items.tool_call.arguments") {
        Ok(value @ Value::Object(_)) => Ok(value),
        _ => Err(error(
            "items.tool_call.arguments",
            format!("the arguments of call {call_id} are not a JSON object"),
        )),
    }
}

/// Inputs of tools that are not plain functions, as the wrapping function's arguments.
fn structured(input: ToolInput) -> Value {
    match input {
        ToolInput::Text(input) => json!({ "input": input }),
        ToolInput::Code { language, source } => match language {
            Some(language) => json!({ "language": language, "code": source }),
            None => json!({ "code": source }),
        },
        ToolInput::Shell {
            commands,
            environment,
        } if environment.is_empty() => json!({ "commands": commands }),
        ToolInput::Shell {
            commands,
            environment,
        } => json!({ "commands": commands, "environment": environment }),
        ToolInput::Search { queries } => json!({ "queries": queries }),
        ToolInput::Approval {
            request_id,
            approved,
            reason,
        } => json!({ "request_id": request_id, "approved": approved, "reason": reason }),
        ToolInput::Arguments(bytes) | ToolInput::Object(gpmux_ir::generation::Json(bytes)) => {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        }
    }
}

/// Content the target has no part for. Readable material becomes text; everything else
/// is dropped and reported.
fn adapt(dialect: Dialect, parts: Vec<Part>, report: &mut Report) -> Vec<Part> {
    let mut out = Vec::with_capacity(parts.len());
    for mut part in parts {
        if part
            .signature
            .take_if(|signature| signature.source.format != dialect.as_str())
            .is_some()
        {
            report.loss("items.signature", "signature belongs to another protocol");
        }
        if dialect != Dialect::OpenAiResponses && !part.citations.is_empty() {
            part.citations.clear();
            report.loss("items.citations", "target history has no citation field");
        }
        part.body = match part.body {
            Content::Refusal(refusal) if matches!(dialect, Dialect::Claude | Dialect::Gemini) => {
                report.loss("items.refusal", "refusal converted to plain text");
                Content::Text(refusal)
            }
            Content::SearchResult {
                title,
                source,
                content,
            } if dialect != Dialect::Claude => {
                report.loss(
                    "items.search_result",
                    "search result converted to plain text",
                );
                let mut out = format!("{title}\n{source}");
                for part in content {
                    if let Content::Text(text) = part.body {
                        out.push('\n');
                        out.push_str(&text);
                    }
                }
                Content::Text(out)
            }
            Content::ToolReference(_) if dialect != Dialect::Claude => {
                report.loss("items.tool_reference", "target has no tool reference");
                continue;
            }
            Content::ExecutableCode { .. } | Content::CodeResult { .. }
                if dialect != Dialect::Gemini =>
            {
                report.loss(
                    "items.code_execution",
                    "earlier hosted code execution cannot be replayed",
                );
                continue;
            }
            body => body,
        };
        out.push(part);
    }
    out
}

/// Tool output as parts the target can carry. Structured values keep their JSON text.
pub(crate) fn output_parts(
    output: ToolOutput,
    dialect: Dialect,
    report: &mut Report,
) -> Result<Vec<Part>> {
    let parts = match output {
        ToolOutput::Text(value) => vec![text(value)],
        ToolOutput::Json(json) => {
            vec![text(String::from_utf8(json.0.into()).map_err(|_| {
                error("items.tool_result", "output is not UTF-8")
            })?)]
        }
        ToolOutput::Parts(parts) => parts,
        ToolOutput::Error { code, message } => vec![text(match code {
            Some(code) => format!("{code}: {message}"),
            None => message,
        })],
        ToolOutput::ApprovalRequired { .. } => {
            return Err(error(
                "items.tool_result",
                "tool approval requests cannot be converted",
            ));
        }
    };
    Ok(adapt(dialect, parts, report))
}

/// The mark on the last marked part, for targets that cache the whole result.
pub(crate) fn take_mark(parts: &mut [Part]) -> Option<CacheControl> {
    parts
        .iter_mut()
        .rev()
        .find_map(|part| part.cache_control.take())
}
