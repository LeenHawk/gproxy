//! Tool declarations and tool choice.
use crate::generation::{
    Report, error,
    request::{
        Result,
        controls::{ignore, json_bytes, lose, open_json},
        fields::{Fields, Path, put},
        mcp, names,
        tools::{self, Choice, Declared, tool, tool_name},
    },
};
use gyrcora_ir::generation::{
    Execution, Field, Grammar, ImageConfig, Tool, ToolChoice, ToolClass, ToolKind, ToolName,
    ToolSelector,
};
use gyrcora_protocol::Dialect;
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
                location: tools::location(&mut fields),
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
            let (mut execution, mut listed) = (Execution::Client, None);
            if let Some(environment) = fields.take("environment") {
                let at = at.key("environment");
                let mut environment = Fields::new(environment, &at)?;
                if environment.required::<String>("type")? == "local" {
                    listed = skills(&mut environment, report)?;
                    environment.finish(report);
                } else {
                    execution = Execution::Server;
                }
            }
            let mut out = tool("shell", ToolKind::Shell, execution);
            out.description = listed;
            out
        }
        "apply_patch" => tool("apply_patch", ToolKind::ApplyPatch, Execution::Client),
        "tool_search" => {
            if fields.get::<String>("execution")?.as_deref() == Some("client") {
                let kind = ToolKind::Discovery {
                    parameters: fields
                        .take("parameters")
                        .map_or(Field::Absent, |schema| Field::Value(json_bytes(&schema))),
                };
                tool("tool_search", kind, Execution::Client)
            } else {
                fields.lost(
                    &["tools.parameters"],
                    "the hosted search has its own parameters",
                    report,
                );
                tool("tool_search", ToolKind::ToolSearch, Execution::Server)
            }
        }
        "mcp" => match mcp::decode_responses(&mut fields, report)? {
            Some(tool) => tool,
            None => return Ok(None),
        },
        _ => {
            report.loss("tools", "tool type has no counterpart in other protocols");
            return Ok(None);
        }
    };
    out.description = description.or(out.description);
    out.defer_loading = defer_loading;
    fields.finish(report);
    Ok(Some(out))
}

/// Files on the client's machine that explain how to do a task.
fn skills(environment: &mut Fields<'_>, report: &mut Report) -> Result<Option<String>> {
    let parent = environment.at.key("skills");
    let mut out = String::new();
    for (index, skill) in environment.array("skills")?.into_iter().enumerate() {
        let at = parent.index(index);
        let mut skill = Fields::new(skill, &at)?;
        let name: String = skill.required("name")?;
        let description: String = skill.required("description")?;
        let path: String = skill.required("path")?;
        skill.finish(report);
        out.push_str(&format!("\n- {name} ({path}): {description}"));
    }
    Ok((!out.is_empty()).then(|| format!("Skills to read before a task that they cover:{out}")))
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

/// Built-in tools are selected by type, which maps to the name used when decoding tools.
pub(super) fn chosen(kind: Option<String>, fields: &mut Fields<'_>) -> Result<ToolSelector> {
    let mut class = ToolClass::Builtin;
    let mut namespace = None;
    let name = match kind.as_deref() {
        Some(kind @ ("function" | "custom")) => {
            class = match kind {
                "custom" => ToolClass::Custom,
                _ => ToolClass::Function,
            };
            namespace = fields.get("namespace")?;
            fields.required("name")?
        }
        Some("namespace") => {
            class = ToolClass::Namespace;
            fields.required("name")?
        }
        Some("mcp") => fields.required("server_label")?,
        Some(kind) if kind.starts_with("web_search") => "web_search".into(),
        Some("code_interpreter") => "code_execution".into(),
        Some("computer" | "computer_use" | "computer_use_preview") => "computer".into(),
        Some(kind) => kind.into(),
        None => return Err(fields.at.key("type").error("required field is missing")),
    };
    Ok(ToolSelector {
        class: Some(class),
        tool: ToolName { namespace, name },
    })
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
        let value = match tool.kind {
            ToolKind::Mcp { .. } => mcp::encode_responses(tool, search, report),
            _ => encode_tool(&name, tool, search, report)?,
        };
        if let Some(value) = value {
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
            let schema = tools::parameters(&parameters, &strict)?;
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
            location,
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
            if let Some(location) = location {
                let mut place = tools::encode_location(location);
                place.insert("type".into(), "approximate".into());
                out.insert("user_location".into(), place.into());
            }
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
        "mcp" => json!({ "type": "mcp", "server_label": tool.name }),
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
