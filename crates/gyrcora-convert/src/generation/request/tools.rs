//! Tool declarations and output formats shared by the request encoders.
use super::{
    Result,
    controls::{is_true, json_bytes, open_json},
    fields::{Fields, put, value},
    names,
    schema::{self, Subset},
};
use crate::generation::Report;
use gyrcora_ir::generation::{
    Execution, Field, Json, Location, Tool, ToolChoice, ToolClass, ToolKind, ToolName, ToolSelector,
};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};

pub(crate) fn tool(name: impl Into<String>, kind: ToolKind, execution: Execution) -> Tool {
    Tool {
        name: name.into(),
        description: None,
        kind,
        execution,
        cache_control: None,
        defer_loading: None,
    }
}

pub(crate) fn web_search(context_size: Option<String>) -> ToolKind {
    ToolKind::WebSearch {
        allowed_domains: Vec::new(),
        blocked_domains: Vec::new(),
        context_size,
        max_uses: None,
        location: None,
    }
}

pub(crate) fn function(parameters: Option<Value>, strict: Field<bool>) -> ToolKind {
    ToolKind::Function {
        parameters: parameters.map_or(Field::Absent, |value| Field::Value(json_bytes(&value))),
        strict,
        response_schema: None,
        examples: Vec::new(),
    }
}

pub(crate) fn tool_name(name: String) -> ToolName {
    ToolName {
        namespace: None,
        name,
    }
}

pub(crate) fn by_name(name: String) -> ToolSelector {
    tool_name(name).into()
}

/// The approximate location that search tools may carry. Chat nests its fields.
pub(crate) fn location(fields: &mut Fields<'_>) -> Option<Location> {
    let value = fields.take("user_location")?;
    let place = value.get("approximate").unwrap_or(&value);
    let field = |name: &str| place[name].as_str().map(str::to_owned);
    Some(Location {
        city: field("city"),
        region: field("region"),
        country: field("country"),
        timezone: field("timezone"),
    })
}

pub(crate) fn encode_location(location: Location) -> Map<String, Value> {
    let mut out = Map::new();
    put(&mut out, "city", location.city);
    put(&mut out, "region", location.region);
    put(&mut out, "country", location.country);
    put(&mut out, "timezone", location.timezone);
    out
}

/// A tool the target request declares, under its wire name.
pub(crate) struct Declared {
    pub name: String,
    /// The tool's `type` on the target's wire. A function may share a hosted tool's name.
    pub kind: String,
}

/// A tool choice whose names all refer to declared tools.
pub(crate) enum Choice {
    Auto,
    None,
    Required,
    Named(Declared),
    Allowed {
        required: bool,
        tools: Vec<Declared>,
    },
}

pub(crate) fn choice(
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
    let find = |selector: &ToolSelector| {
        let name = names::wire(dialect, &selector.tool);
        let mut tools = declared.iter().filter(|tool| tool.name == name);
        let tool = tools.find(|tool| match (selector.class, tool.kind.as_str()) {
            (None, _) | (_, "") => true,
            (Some(ToolClass::Function), kind) => kind == "function",
            (Some(ToolClass::Custom), kind) => kind == "custom",
            (Some(ToolClass::Namespace), kind) => kind == "namespace",
            (Some(ToolClass::Builtin), kind) => !matches!(kind, "function" | "custom"),
        })?;
        let kind = tool.kind.clone();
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
pub(crate) fn openai_schema(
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

/// The schema of a function's arguments. Without one it takes none, and only a closed
/// object says so in strict mode.
pub(crate) fn parameters(schema: &Field<Json>, strict: &Field<bool>) -> Result<Value> {
    Ok(match schema {
        Field::Value(schema) => open_json(schema, "tools.parameters")?,
        _ if is_true(strict) => json!({
            "type": "object", "properties": {}, "required": [], "additionalProperties": false
        }),
        _ => json!({ "type": "object", "properties": {} }),
    })
}

/// A strict schema outside OpenAI's subset would fail the whole request.
pub(crate) fn openai_strict(
    schema: &Value,
    strict: Field<bool>,
    field: &'static str,
    report: &mut Report,
) -> Option<bool> {
    let strict = value(strict)?;
    Some(strict && fits(Subset::OpenAi, schema, field, report))
}

/// Claude's tools are not strict unless they say so.
pub(crate) fn claude_strict(schema: &Value, strict: &Field<bool>, report: &mut Report) -> bool {
    is_true(strict) && fits(Subset::Claude, schema, "tools.strict", report)
}

fn fits(subset: Subset, schema: &Value, field: &'static str, report: &mut Report) -> bool {
    schema::strict(subset, schema)
        .inspect_err(|reason| report.loss(field, reason))
        .is_ok()
}

/// The function that stands in for a free-text tool where only functions exist.
pub(crate) fn wrapped_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "input": { "type": "string" } },
        "required": ["input"],
        "additionalProperties": false
    })
}

pub(crate) fn wrapped_description(tool: &Tool) -> String {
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
