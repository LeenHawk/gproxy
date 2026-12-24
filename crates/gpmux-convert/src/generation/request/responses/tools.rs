//! Tool declarations and tool choice.
use crate::generation::{
    Report, error,
    request::{
        Result,
        controls::{ignore, json_bytes, lose, open_json},
        fields::{Fields, Path, put},
        names,
        tools::{self, Choice, Declared, tool, tool_name},
    },
};
use gpmux_ir::generation::{
    Approval, Execution, Field, Grammar, ImageConfig, Tool, ToolChoice, ToolKind, ToolName,
};
use gpmux_protocol::Dialect;
use serde_json::{Map, Value, json};

const RESPONSES: Dialect = Dialect::OpenAiResponses;

pub(super) fn decode(values: Vec<Value>, at: &Path<'_>, report: &mut Report) -> Result<Vec<Tool>> {
    let mut out = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        out.extend(decode_tool(value, &at.index(index), report)?);
    }
    Ok(out)
}

fn decode_tool(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<Tool>> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let description = fields.get("description")?;
    let defer_loading = fields.get("defer_loading")?;
    if let Some(Value::Array(callers)) = fields.take("allowed_callers") {
        lose(
            callers.iter().any(|caller| caller != "direct"),
            "tools.allowed_callers",
            "programmatic tool calling is not carried across protocols",
            report,
        );
    }
    let mut out = match kind.as_str() {
        "function" => {
            fields.lost(&["tools.async"], "target tools are synchronous", report);
            let name = fields.required::<String>("name")?;
            let parameters = fields.take("parameters");
            let mut kind = tools::function(parameters, fields.field("strict")?);
            if let ToolKind::Function {
                response_schema, ..
            } = &mut kind
            {
                *response_schema = fields.take("output_schema").map(|value| json_bytes(&value));
            }
            tool(name, kind, Execution::Client)
        }
        "custom" => {
            fields.lost(&["tools.async"], "target tools are synchronous", report);
            let mut grammar = None;
            if let Some(format) = fields.take("format") {
                let at = at.key("format");
                let mut format = Fields::new(format, &at)?;
                if format.required::<String>("type")? == "grammar" {
                    grammar = Some(Grammar {
                        syntax: format.required("syntax")?,
                        definition: format.required("definition")?,
                    });
                }
                format.finish(report);
            }
            tool(
                fields.required::<String>("name")?,
                ToolKind::Custom { grammar },
                Execution::Client,
            )
        }
        "namespace" => {
            let members = decode(fields.array("tools")?, &at.key("tools"), report)?;
            tool(
                fields.required::<String>("name")?,
                ToolKind::Namespace(members),
                Execution::Client,
            )
        }
        "web_search"
        | "web_search_2025_08_26"
        | "web_search_preview"
        | "web_search_preview_2025_03_11" => {
            tools::drop_location(&mut fields, report);
            fields.lost(
                &["tools.image_settings", "tools.search_content_types"],
                "image search is not carried across protocols",
                report,
            );
            let mut domains = None;
            if let Some(filters) = fields.take("filters") {
                let at = at.key("filters");
                let mut filters = Fields::new(filters, &at)?;
                domains = filters.get("allowed_domains")?;
                filters.finish(report);
            }
            let kind = ToolKind::WebSearch {
                allowed_domains: domains.unwrap_or_default(),
                blocked_domains: Vec::new(),
                context_size: fields.get("search_context_size")?,
                max_uses: None,
            };
            tool("web_search", kind, Execution::Server)
        }
        "file_search" => {
            fields.lost(
                &["tools.ranking_options"],
                "ranking belongs to the vector store",
                report,
            );
            let kind = ToolKind::FileSearch {
                stores: fields.get("vector_store_ids")?.unwrap_or_default(),
                max_results: fields.get("max_num_results")?,
                filter: fields.take("filters").map(|filter| json_bytes(&filter)),
            };
            tool("file_search", kind, Execution::Server)
        }
        "code_interpreter" => {
            let (mut container, mut files) = (None, Vec::new());
            match fields.take("container") {
                Some(Value::String(id)) => container = Some(id),
                Some(value) => {
                    let at = at.key("container");
                    let mut auto = Fields::new(value, &at)?;
                    auto.take("type");
                    files = auto.get("file_ids")?.unwrap_or_default();
                    auto.lost(
                        &[
                            "tools.container.memory_limit",
                            "tools.container.network_policy",
                        ],
                        "container limits belong to the upstream",
                        report,
                    );
                    auto.finish(report);
                }
                None => {}
            }
            tool(
                "code_execution",
                ToolKind::CodeExecution { container, files },
                Execution::Server,
            )
        }
        "image_generation" => {
            let config = ImageConfig {
                size: fields.get("size")?,
                aspect_ratio: None,
                quality: fields.get("quality")?,
                background: fields.get("background")?,
                format: fields.get("output_format")?,
                compression: fields.get("output_compression")?,
                partial_images: fields.get("partial_images")?,
            };
            fields.lost(
                &[
                    "tools.action",
                    "tools.input_fidelity",
                    "tools.input_image_mask",
                    "tools.moderation",
                    "tools.model",
                    "tools.frame_count",
                    "tools.frame_duration_ms",
                    "tools.complexity",
                    "tools.svg",
                ],
                "OpenAI-only image setting",
                report,
            );
            tool(
                "image_generation",
                ToolKind::ImageGeneration(Box::new(config)),
                Execution::Server,
            )
        }
        "computer" | "computer_use_preview" => {
            let kind = ToolKind::Computer {
                width: fields.get("display_width")?,
                height: fields.get("display_height")?,
                environment: fields.get("environment")?,
            };
            tool("computer", kind, Execution::Client)
        }
        "local_shell" => tool("local_shell", ToolKind::Shell, Execution::Client),
        "shell" => {
            let environment = fields.take("environment");
            let local = environment
                .as_ref()
                .is_none_or(|value| value.get("type").is_some_and(|kind| kind == "local"));
            let execution = if local {
                Execution::Client
            } else {
                Execution::Server
            };
            tool("shell", ToolKind::Shell, execution)
        }
        "apply_patch" => tool("apply_patch", ToolKind::ApplyPatch, Execution::Client),
        "tool_search" => {
            let client = fields.get::<String>("execution")?.as_deref() == Some("client");
            fields.lost(
                &["tools.parameters"],
                "the search tool's own parameters are not carried",
                report,
            );
            let execution = if client {
                Execution::Client
            } else {
                Execution::Server
            };
            tool("tool_search", ToolKind::ToolSearch, execution)
        }
        "mcp" => {
            // The connection may hold credentials, so nothing of it is carried or reported.
            fields.lost(
                &[
                    "tools.mcp.server_url",
                    "tools.mcp.connector_id",
                    "tools.mcp.tunnel_id",
                    "tools.mcp.authorization",
                    "tools.mcp.headers",
                ],
                "MCP connections are not carried across protocols",
                report,
            );
            let names = |value: &Value| -> Option<Vec<String>> {
                let list = value
                    .as_array()
                    .or_else(|| value["tool_names"].as_array())?;
                Some(
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(Into::into)
                        .collect(),
                )
            };
            let approval = fields
                .take("require_approval")
                .and_then(|value| match &value {
                    Value::String(mode) if mode == "never" => Some(Approval::Never),
                    Value::String(_) => Some(Approval::Always),
                    filter => names(&filter["always"]).map(Approval::ForTools),
                });
            let server: String = fields.required("server_label")?;
            let kind = ToolKind::Mcp {
                server: server.clone(),
                allowed_tools: fields.take("allowed_tools").as_ref().and_then(names),
                approval,
            };
            fields.take("server_description");
            tool(server, kind, Execution::Server)
        }
        _ => {
            report.loss("tools", "tool type has no counterpart in other protocols");
            return Ok(None);
        }
    };
    out.description = description;
    out.defer_loading = defer_loading;
    fields.finish(report);
    Ok(Some(out))
}

pub(super) fn decode_choice(
    value: Value,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<ToolChoice> {
    let value = match value {
        Value::String(mode) => {
            return match mode.as_str() {
                "auto" => Ok(ToolChoice::Auto),
                "none" => Ok(ToolChoice::None),
                "required" => Ok(ToolChoice::Required),
                _ => Err(at.error("unknown tool choice")),
            };
        }
        value => value,
    };
    let mut choice = Fields::new(value, at)?;
    let kind: Option<String> = choice.get("type")?;
    let out = if kind.as_deref() == Some("allowed_tools") {
        let required = choice.required::<String>("mode")? == "required";
        let parent = at.key("tools");
        let tools = choice
            .array("tools")?
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let at = parent.index(index);
                let mut tool = Fields::new(value, &at)?;
                let kind = tool.get("type")?;
                chosen(kind, &mut tool)
            })
            .collect::<Result<_>>()?;
        ToolChoice::Allowed { required, tools }
    } else {
        ToolChoice::Named(chosen(kind, &mut choice)?)
    };
    choice.finish(report);
    Ok(out)
}

/// Hosted tools are chosen by type. Their type maps to the name used when decoding tools.
fn chosen(kind: Option<String>, fields: &mut Fields<'_>) -> Result<ToolName> {
    let name = match kind.as_deref() {
        Some("function" | "custom") => {
            return Ok(ToolName {
                namespace: fields.get("namespace")?,
                name: fields.required("name")?,
            });
        }
        Some("mcp") => return Ok(tool_name(fields.required("server_label")?)),
        Some(kind) if kind.starts_with("web_search") => "web_search",
        Some("code_interpreter") => "code_execution",
        Some("computer" | "computer_use" | "computer_use_preview") => "computer",
        Some(kind) => kind,
        None => return Err(fields.at.key("type").error("required field is missing")),
    };
    Ok(tool_name(name.into()))
}

pub(super) fn encode(list: Vec<Tool>, report: &mut Report) -> Result<(Vec<Value>, Vec<Declared>)> {
    let mut out = Vec::with_capacity(list.len());
    let mut declared = Vec::with_capacity(list.len());
    // Deferred tools are only reachable through a hosted search over them.
    let search = list.iter().any(|tool| {
        matches!(tool.kind, ToolKind::ToolSearch) && matches!(tool.execution, Execution::Server)
    });
    for tool in list {
        let name = names::wire(RESPONSES, &tool_name(tool.name.clone()));
        if let Some(value) = encode_tool(&name, tool, search, report)? {
            let kind = value["type"].as_str().unwrap_or_default().to_owned();
            out.push(value);
            declared.push(Declared { name, kind });
        }
    }
    Ok((out, declared))
}

fn encode_tool(name: &str, tool: Tool, search: bool, report: &mut Report) -> Result<Option<Value>> {
    let Tool {
        name: _,
        description,
        kind,
        execution: _,
        cache_control,
        defer_loading,
    } = tool;
    ignore(
        cache_control.is_some(),
        "tools.cache_control",
        "only affects cost",
        report,
    );
    let mut out = Map::new();
    let deferrable = match kind {
        ToolKind::Function {
            parameters,
            strict,
            response_schema,
            examples,
        } => {
            lose(
                !examples.is_empty(),
                "tools.examples",
                "target has no tool input examples",
                report,
            );
            out.insert("type".into(), "function".into());
            out.insert("name".into(), name.into());
            put(&mut out, "description", description);
            let schema = match parameters {
                Field::Value(schema) => open_json(&schema, "tools.parameters")?,
                Field::Absent | Field::Null => json!({ "type": "object", "properties": {} }),
            };
            // An omitted flag means strict here and not strict everywhere else.
            let strict = tools::openai_strict(&schema, strict, "tools.strict", report);
            out.insert("strict".into(), strict.unwrap_or(false).into());
            out.insert("parameters".into(), schema);
            if let Some(schema) = response_schema {
                out.insert(
                    "output_schema".into(),
                    open_json(&schema, "tools.response_schema")?,
                );
            }
            true
        }
        ToolKind::Custom { grammar } => {
            out.insert("type".into(), "custom".into());
            out.insert("name".into(), name.into());
            put(&mut out, "description", description);
            if let Some(grammar) = grammar {
                out.insert(
                    "format".into(),
                    json!({
                        "type": "grammar",
                        "syntax": grammar.syntax,
                        "definition": grammar.definition
                    }),
                );
            }
            true
        }
        ToolKind::Namespace(members) => {
            out.insert("type".into(), "namespace".into());
            out.insert("name".into(), name.into());
            out.insert("description".into(), description.unwrap_or_default().into());
            out.insert("tools".into(), encode(members, report)?.0.into());
            false
        }
        ToolKind::WebSearch {
            allowed_domains,
            blocked_domains,
            context_size,
            max_uses,
        } => {
            if !blocked_domains.is_empty() {
                return Err(error(
                    "tools.web_search.blocked_domains",
                    "target cannot block search domains",
                ));
            }
            lose(
                max_uses.is_some(),
                "tools.web_search.max_uses",
                "target has no limit per tool",
                report,
            );
            out.insert("type".into(), "web_search".into());
            if !allowed_domains.is_empty() {
                out.insert(
                    "filters".into(),
                    json!({ "allowed_domains": allowed_domains }),
                );
            }
            put(&mut out, "search_context_size", context_size);
            false
        }
        ToolKind::CodeExecution { container, files } => {
            lose(
                container.is_some() || !files.is_empty(),
                "tools.code_execution.container",
                "containers belong to the upstream that made them",
                report,
            );
            out.insert("type".into(), "code_interpreter".into());
            out.insert("container".into(), json!({ "type": "auto" }));
            false
        }
        ToolKind::ToolSearch if search => {
            out.insert("type".into(), "tool_search".into());
            false
        }
        _ => {
            report.loss(
                "tools",
                "target has no equivalent of this hosted or built-in tool",
            );
            return Ok(None);
        }
    };
    if defer_loading == Some(true) {
        if search && deferrable {
            out.insert("defer_loading".into(), true.into());
        } else {
            report.loss(
                "tools.defer_loading",
                "deferred tools are declared up front",
            );
        }
    }
    Ok(Some(out.into()))
}

pub(super) fn encode_choice(choice: Choice) -> Value {
    let name = |tool: Declared| match tool.kind.as_str() {
        "function" | "custom" => json!({ "type": tool.kind, "name": tool.name }),
        // The choice still uses the preview name of the search tool.
        "web_search" => json!({ "type": "web_search_preview" }),
        _ => json!({ "type": tool.kind }),
    };
    match choice {
        Choice::Auto => "auto".into(),
        Choice::None => "none".into(),
        Choice::Required => "required".into(),
        Choice::Named(tool) => name(tool),
        Choice::Allowed { required, tools } => json!({
            "type": "allowed_tools",
            "mode": if required { "required" } else { "auto" },
            "tools": tools.into_iter().map(name).collect::<Vec<_>>()
        }),
    }
}
