//! The text of a prompt, for counting it without an upstream. Media, IDs, signatures
//! and encrypted content are left out, because the text encoder cannot read them.
use super::{
    Result,
    count_tokens::{countable, embedded},
};
use crate::{Applied, family::error, generation::request::decode};
use gyrcora_ir::generation::{
    Content, Field, Item, ItemBody, Json, Message, Part, Thought, Tool, ToolCall, ToolInput,
    ToolKind, ToolOutput, ToolResult,
};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value};

/// Reads the body of a count or generation request.
pub fn prompt(dialect: Dialect, body: &[u8]) -> Result<String> {
    let body: Map<String, Value> =
        serde_json::from_slice(body).map_err(|_| error("body", "expected a JSON object"))?;
    let body = match dialect {
        Dialect::Gemini => embedded(body)?,
        _ => body,
    };
    let input = countable(decode(dialect, body.into(), &mut Applied::default())?);
    let mut text = Text::default();
    if let Field::Value(messages) = &input.instructions {
        messages.iter().for_each(|message| text.message(message));
    }
    if let Field::Value(prompt) = &input.context.prompt {
        prompt.variables.values().for_each(|part| text.part(part));
    }
    if let Field::Value(items) = &input.items {
        items.iter().for_each(|item| text.item(item));
    }
    if let Field::Value(tools) = &input.tools {
        tools.iter().for_each(|tool| text.tool(tool));
    }
    Ok(text.0)
}

#[derive(Default)]
struct Text(String);

impl Text {
    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        self.0.push_str(text);
    }

    fn json(&mut self, value: &Json) {
        self.raw(&value.0);
    }

    fn raw(&mut self, value: &[u8]) {
        if let Ok(text) = std::str::from_utf8(value)
            && !matches!(text.trim(), "null" | "{}" | "[]" | "\"\"")
        {
            self.push(text);
        }
    }

    fn message(&mut self, message: &Message) {
        self.parts(&message.content);
    }

    fn parts(&mut self, parts: &[Part]) {
        parts.iter().for_each(|part| self.part(part));
    }

    fn thought(&mut self, thought: &Thought) {
        let shown = match thought.text.is_empty() {
            true => &thought.summary,
            false => &thought.text,
        };
        shown.iter().for_each(|text| self.push(text));
    }

    fn part(&mut self, part: &Part) {
        match &part.body {
            Content::Text(text) | Content::Refusal(text) => self.push(text),
            Content::Reasoning(thought) => self.thought(thought),
            Content::Media(media) => {
                for text in [&media.title, &media.transcript].into_iter().flatten() {
                    self.push(text);
                }
            }
            Content::ToolCall(call) => self.call(call),
            Content::ToolResult(result) => self.result(result),
            Content::ToolReference(_) => {}
            Content::SearchResult { title, content, .. } => {
                self.push(title);
                self.parts(content);
            }
            Content::ExecutableCode { code, .. } => self.push(code),
            Content::CodeResult { output, .. } => self.push(output),
        }
    }

    fn item(&mut self, item: &Item) {
        match &item.body {
            ItemBody::Message(message) => self.message(message),
            ItemBody::Reasoning(thought) => self.thought(thought),
            ItemBody::ToolCall(call) => self.call(call),
            ItemBody::ToolResult(result) => self.result(result),
            ItemBody::Compaction { summary, .. } => {
                summary.iter().for_each(|text| self.push(text));
            }
            ItemBody::AgentMessage { content, .. } | ItemBody::AgentResult { content, .. } => {
                self.parts(content);
            }
            ItemBody::AgentCall { arguments, .. } => self.raw(arguments),
            ItemBody::AddTools(tools) => tools.iter().for_each(|tool| self.tool(tool)),
            ItemBody::Configuration(update) => {
                if let Field::Value(tools) = &update.tools {
                    tools.iter().for_each(|tool| self.tool(tool));
                }
            }
            ItemBody::Reference(_) | ItemBody::CompactionTrigger | ItemBody::RemoveTools(_) => {}
        }
    }

    fn call(&mut self, call: &ToolCall) {
        self.push(&call.tool.name);
        match &call.input {
            ToolInput::Arguments(bytes) => self.raw(bytes),
            ToolInput::Object(json) | ToolInput::Builtin { input: json, .. } => self.json(json),
            ToolInput::Text(text) | ToolInput::Code { source: text, .. } => self.push(text),
            ToolInput::Search { queries } => queries.iter().for_each(|text| self.push(text)),
            ToolInput::Approval { reason, .. } => reason.iter().for_each(|text| self.push(text)),
        }
    }

    fn result(&mut self, result: &ToolResult) {
        match &result.output {
            ToolOutput::Text(text) | ToolOutput::Error { message: text, .. } => self.push(text),
            ToolOutput::Json(json) => self.json(json),
            ToolOutput::Parts(parts) => self.parts(parts),
            ToolOutput::Found(_) | ToolOutput::ApprovalRequired { .. } => {}
        }
    }

    fn tool(&mut self, tool: &Tool) {
        // The vendor defines the text of its built-in tools.
        let schema = match &tool.kind {
            ToolKind::Function { parameters, .. } => match parameters {
                Field::Value(schema) => Some(schema),
                _ => None,
            },
            ToolKind::Custom { .. } | ToolKind::Namespace(_) => None,
            _ => return,
        };
        self.push(&tool.name);
        tool.description.iter().for_each(|text| self.push(text));
        schema.into_iter().for_each(|schema| self.json(schema));
        match &tool.kind {
            ToolKind::Custom {
                grammar: Some(grammar),
            } => self.push(&grammar.definition),
            ToolKind::Namespace(tools) => tools.iter().for_each(|tool| self.tool(tool)),
            _ => {}
        }
    }
}
