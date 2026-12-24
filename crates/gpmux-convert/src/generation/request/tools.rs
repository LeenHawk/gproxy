//! Tool declarations and output formats shared by the request encoders.
use super::{
    Result,
    controls::{json_bytes, open_json},
    fields::{Fields, put, value},
    names, schema,
};
use crate::generation::Report;
use gpmux_ir::generation::{Execution, Field, Json, Tool, ToolChoice, ToolKind, ToolName};
use gpmux_protocol::Dialect;
use serde_json::{Map, Value, json};

pub(super) fn tool(name: impl Into<String>, kind: ToolKind, execution: Execution) -> Tool {
    Tool {
        name: name.into(),
        description: None,
        kind,
        execution,
        cache_control: None,
        defer_loading: None,
    }
}

pub(super) fn web_search(context_size: Option<String>) -> ToolKind {
    ToolKind::WebSearch {
        allowed_domains: Vec::new(),
        blocked_domains: Vec::new(),
        context_size,
        max_uses: None,
    }
}

pub(super) fn function(parameters: Option<Value>, strict: Field<bool>) -> ToolKind {
    ToolKind::Function {
        parameters: parameters.map_or(Field::Absent, |value| Field::Value(json_bytes(&value))),
        strict,
        response_schema: None,
        examples: Vec::new(),
    }
}

pub(super) fn tool_name(name: String) -> ToolName {
    ToolName {
        namespace: None,
        name,
    }
}

/// Reports the approximate location that search tools may carry. Search still works
/// without it, only less locally.
pub(super) fn drop_location(fields: &mut Fields<'_>, report: &mut Report) {
    fields.lost(
        &["tools.web_search.user_location"],
        "search location is not carried across protocols",
        report,
    );
}

/// Member tools of a namespace, for targets with a flat tool list.
pub(super) fn flatten(tools: Vec<Tool>, report: &mut Report) -> Vec<(ToolName, Tool)> {
    let mut out = Vec::with_capacity(tools.len());
    for mut tool in tools {
        let ToolKind::Namespace(members) = tool.kind else {
            out.push((tool_name(tool.name.clone()), tool));
            continue;
        };
        tool.kind = ToolKind::Namespace(Vec::new());
        report.loss("tools.namespace", "members declared as separate tools");
        for mut member in members {
            // The members refer to what the namespace description explains.
            member.description = match (&tool.description, member.description.take()) {
                (Some(outer), Some(inner)) => Some(format!("{outer}\n{inner}")),
                (outer, inner) => inner.or_else(|| outer.clone()),
            };
            out.push((
                ToolName {
                    namespace: Some(tool.name.clone()),
                    name: member.name.clone(),
                },
                member,
            ));
        }
    }
    out
}

/// A tool the target request declares, under its wire name.
pub(super) struct Declared {
    pub name: String,
    /// The tool's `type` on the target's wire. A function may share a hosted tool's name.
    pub kind: String,
}

/// A tool choice whose names all refer to declared tools.
pub(super) enum Choice {
    Auto,
    None,
    Required,
    Named(Declared),
    Allowed {
        required: bool,
        tools: Vec<Declared>,
    },
}

pub(super) fn choice(
    choice: Field<ToolChoice>,
    dialect: Dialect,
    declared: &[Declared],
    report: &mut Report,
) -> Option<Choice> {
    let choice = value(choice)?;
    if declared.is_empty() {
        // Every target rejects a choice without tools.
        if !matches!(choice, ToolChoice::Auto | ToolChoice::None) {
            report.loss("tool_choice", "the request declares no tool for the target");
        }
        return None;
    }
    let find = |name: &ToolName| {
        let name = names::wire(dialect, name);
        let kind = declared.iter().find(|tool| tool.name == name)?.kind.clone();
        Some(Declared { name, kind })
    };
    Some(match choice {
        ToolChoice::Auto => Choice::Auto,
        ToolChoice::None => Choice::None,
        ToolChoice::Required => Choice::Required,
        ToolChoice::Named(name) => match find(&name) {
            Some(tool) => Choice::Named(tool),
            None => {
                report.loss(
                    "tool_choice",
                    "the chosen tool is not available to the target",
                );
                return None;
            }
        },
        ToolChoice::Allowed { required, tools } => {
            let count = tools.len();
            let tools: Vec<_> = tools.iter().filter_map(find).collect();
            if tools.len() < count {
                report.loss(
                    "tool_choice.allowed_tools",
                    "some allowed tools are not available to the target",
                );
            }
            if tools.is_empty() {
                // Nothing allowed is left, so the model must not call anything else.
                Choice::None
            } else {
                Choice::Allowed { required, tools }
            }
        }
    })
}

/// OpenAI's `{name, description, schema, strict}` object for structured output.
pub(super) fn openai_schema(
    name: Option<String>,
    description: Option<String>,
    schema: &Json,
    strict: Field<bool>,
    report: &mut Report,
) -> Result<Map<String, Value>> {
    let schema = open_json(schema, "output.format.schema")?;
    let mut out = Map::new();
    // The name is required and only labels the schema for the model.
    out.insert(
        "name".into(),
        name.unwrap_or_else(|| "output".into()).into(),
    );
    put(&mut out, "description", description);
    put(
        &mut out,
        "strict",
        openai_strict(&schema, strict, "output.format.strict", report),
    );
    out.insert("schema".into(), schema);
    Ok(out)
}

/// A strict schema outside OpenAI's subset would fail the whole request.
pub(super) fn openai_strict(
    schema: &Value,
    strict: Field<bool>,
    field: &'static str,
    report: &mut Report,
) -> Option<bool> {
    let strict = value(strict)?;
    if strict && !schema::openai_strict(schema) {
        report.loss(field, "the schema is outside the target's strict subset");
        return Some(false);
    }
    Some(strict)
}

/// The function that stands in for a free-text tool where only functions exist.
pub(super) fn wrapped_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "input": { "type": "string" } },
        "required": ["input"],
        "additionalProperties": false
    })
}

pub(super) fn wrapped_description(tool: &Tool) -> String {
    let mut out = tool.description.clone().unwrap_or_default();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str("Put the complete raw tool input in `input`.");
    if let ToolKind::Custom {
        grammar: Some(grammar),
    } = &tool.kind
    {
        out.push_str(&format!(
            " It must match this {} grammar:\n{}",
            grammar.syntax, grammar.definition
        ));
    }
    out
}
