//! Tool declarations and tool choice.
use crate::generation::{
    Report,
    request::{
        Result,
        controls::{claude_cache, decode_claude_cache, json_bytes, lose, open_json},
        fields::{Fields, Path, field, put},
        names,
        tools::{self, Choice, Declared, tool, tool_name, wrapped_description, wrapped_schema},
    },
};
use gpmux_ir::generation::{Execution, Field, Tool, ToolChoice, ToolKind};
use gpmux_protocol::Dialect;
use serde_json::{Map, Value, json};

pub(super) fn decode(values: Vec<Value>, at: &Path<'_>, report: &mut Report) -> Result<Vec<Tool>> {
    let mut out = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        out.extend(decode_tool(value, &at.index(index), report)?);
    }
    Ok(out)
}

fn decode_tool(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<Tool>> {
    let mut fields = Fields::new(value, at)?;
    let kind: Option<String> = fields.get("type")?;
    let kind = kind.as_deref().unwrap_or("custom");
    // Built-in types end in a release date that only selects a version.
    let family = kind
        .rsplit_once('_')
        .filter(|(_, date)| date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(kind, |(family, _)| family);
    let cache_control = decode_claude_cache(&mut fields, report)?;
    let defer_loading = fields.get("defer_loading")?;
    if let Some(Value::Array(callers)) = fields.take("allowed_callers") {
        lose(
            callers.iter().any(|caller| caller != "direct"),
            "tools.allowed_callers",
            "programmatic tool calling is not carried across protocols",
            report,
        );
    }
    let mut out = match family {
        "custom" => {
            fields.ignored(
                &["tools.eager_input_streaming"],
                "only changes how arguments are streamed",
                report,
            );
            let examples = fields.array("input_examples")?;
            let mut kind = tools::function(fields.take("input_schema"), fields.field("strict")?);
            if let ToolKind::Function { examples: list, .. } = &mut kind {
                *list = examples.iter().map(json_bytes).collect();
            }
            let name: String = fields.required("name")?;
            let mut out = tool(name, kind, Execution::Client);
            out.description = fields.get("description")?;
            out
        }
        "web_search" => {
            tools::drop_location(&mut fields, report);
            fields.lost(
                &["tools.response_inclusion"],
                "Claude-only search setting",
                report,
            );
            let kind = ToolKind::WebSearch {
                allowed_domains: fields.get("allowed_domains")?.unwrap_or_default(),
                blocked_domains: fields.get("blocked_domains")?.unwrap_or_default(),
                context_size: None,
                max_uses: fields.get("max_uses")?,
            };
            tool("web_search", kind, Execution::Server)
        }
        "web_fetch" => {
            if fields
                .take("blocked_domains")
                .is_some_and(|domains| domains != json!([]))
            {
                return Err(at
                    .key("blocked_domains")
                    .error("other protocols cannot block fetch domains"));
            }
            fields.lost(
                &[
                    "tools.citations",
                    "tools.max_content_tokens",
                    "tools.response_inclusion",
                    "tools.use_cache",
                ],
                "Claude-only fetch setting",
                report,
            );
            let kind = ToolKind::WebFetch {
                max_uses: fields.get("max_uses")?,
                allowed_domains: fields.get("allowed_domains")?.unwrap_or_default(),
            };
            tool("web_fetch", kind, Execution::Server)
        }
        "code_execution" => tool(
            "code_execution",
            ToolKind::CodeExecution {
                container: None,
                files: Vec::new(),
            },
            Execution::Server,
        ),
        "computer" => {
            fields.lost(
                &["tools.display_number", "tools.enable_zoom"],
                "Claude-only computer setting",
                report,
            );
            let kind = ToolKind::Computer {
                width: fields.get("display_width_px")?,
                height: fields.get("display_height_px")?,
                environment: None,
            };
            tool("computer", kind, Execution::Client)
        }
        "bash" => tool("bash", ToolKind::Shell, Execution::Client),
        "text_editor" => {
            fields.lost(
                &["tools.max_characters"],
                "Claude-only editor setting",
                report,
            );
            let name = fields.get::<String>("name")?;
            let name = name.unwrap_or_else(|| "str_replace_based_edit_tool".into());
            tool(name, ToolKind::TextEditor, Execution::Client)
        }
        "memory" => tool("memory", ToolKind::Memory, Execution::Client),
        "tool_search_tool_bm25" | "tool_search_tool_regex" => {
            tool("tool_search", ToolKind::ToolSearch, Execution::Server)
        }
        "mcp_toolset" => {
            let server: String = fields.required("mcp_server_name")?;
            let mut allowed = None;
            if let Some(Value::Object(configs)) = fields.take("configs") {
                let enabled = configs
                    .into_iter()
                    .filter(|(_, config)| config.get("enabled") == Some(&Value::Bool(true)));
                allowed = Some(enabled.map(|(name, _)| name).collect());
            }
            fields.lost(
                &[
                    "tools.mcp_toolset.default_config",
                    "tools.mcp_toolset.tools",
                ],
                "MCP connections are not carried across protocols",
                report,
            );
            let kind = ToolKind::Mcp {
                server: server.clone(),
                allowed_tools: allowed,
                approval: None,
            };
            tool(server, kind, Execution::Server)
        }
        _ => {
            report.loss("tools", "tool type has no counterpart in other protocols");
            return Ok(None);
        }
    };
    // Built-in tools have a fixed name.
    fields.take("name");
    if family != "custom" {
        fields.ignored(
            &["tools.strict", "tools.input_examples"],
            "built-in tools have a fixed schema",
            report,
        );
    }
    out.cache_control = cache_control;
    out.defer_loading = defer_loading;
    fields.finish(report);
    Ok(Some(out))
}

/// Claude's choice also says whether one turn may contain several calls.
pub(super) fn decode_choice(
    value: Value,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<(Field<ToolChoice>, Field<bool>)> {
    let mut choice = Fields::new(value, at)?;
    let kind: String = choice.required("type")?;
    let out = match kind.as_str() {
        "auto" => ToolChoice::Auto,
        "any" => ToolChoice::Required,
        "none" => ToolChoice::None,
        "tool" => ToolChoice::Named(tool_name(choice.required("name")?)),
        _ => return Err(at.key("type").error("unknown tool choice")),
    };
    let serial: Option<bool> = choice.get("disable_parallel_tool_use")?;
    choice.finish(report);
    Ok((Field::Value(out), field(serial.map(|serial| !serial))))
}

pub(super) fn encode(list: Vec<Tool>, report: &mut Report) -> Result<(Vec<Value>, Vec<Declared>)> {
    let list = tools::flatten(list, report);
    // Claude finds deferred tools only through its own search tool.
    let search = list.iter().any(|(_, tool)| {
        matches!(tool.kind, ToolKind::ToolSearch) && matches!(tool.execution, Execution::Server)
    });
    let mut out = Vec::with_capacity(list.len());
    let mut declared = Vec::with_capacity(list.len());
    for (name, tool) in list {
        let name = names::wire(Dialect::Claude, &name);
        if let Some(value) = encode_tool(&name, tool, search, report)? {
            out.push(value);
            declared.push(Declared {
                name,
                kind: String::new(),
            });
        }
    }
    Ok((out, declared))
}

fn encode_tool(
    name: &str,
    mut tool: Tool,
    search: bool,
    report: &mut Report,
) -> Result<Option<Value>> {
    let wrapped = matches!(tool.kind, ToolKind::Custom { .. });
    if wrapped {
        report.loss(
            "tools.custom",
            "free-text tool declared as a function with one `input` string",
        );
        tool.description = Some(wrapped_description(&tool));
    }
    let Tool {
        name: _,
        description,
        kind,
        execution: _,
        cache_control,
        defer_loading,
    } = tool;
    let mut out = Map::new();
    match kind {
        ToolKind::Function {
            parameters,
            strict,
            response_schema,
            examples,
        } => {
            lose(
                response_schema.is_some(),
                "tools.response_schema",
                "target has no result schema",
                report,
            );
            let mut schema = match parameters {
                Field::Value(schema) => open_json(&schema, "tools.parameters")?,
                Field::Absent | Field::Null => json!({}),
            };
            // Claude requires the object type to be spelled out.
            if let Value::Object(schema) = &mut schema
                && !schema.contains_key("type")
            {
                schema.insert("type".into(), "object".into());
            }
            out.insert("name".into(), name.into());
            put(&mut out, "description", description);
            out.insert("input_schema".into(), schema);
            if let Field::Value(true) = strict {
                out.insert("strict".into(), true.into());
            }
            if !examples.is_empty() {
                let examples = examples
                    .iter()
                    .map(|example| open_json(example, "tools.examples"))
                    .collect::<Result<Vec<_>>>()?;
                out.insert("input_examples".into(), examples.into());
            }
        }
        ToolKind::Custom { .. } => {
            out.insert("name".into(), name.into());
            put(&mut out, "description", description);
            out.insert("input_schema".into(), wrapped_schema());
        }
        ToolKind::WebSearch {
            allowed_domains,
            blocked_domains,
            context_size,
            max_uses,
        } => {
            lose(
                context_size.is_some(),
                "tools.web_search.context_size",
                "target has no search context size",
                report,
            );
            out.insert("type".into(), "web_search_20250305".into());
            out.insert("name".into(), "web_search".into());
            domains(&mut out, allowed_domains, blocked_domains);
            put(&mut out, "max_uses", max_uses);
        }
        ToolKind::WebFetch {
            max_uses,
            allowed_domains,
        } => {
            out.insert("type".into(), "web_fetch_20250910".into());
            out.insert("name".into(), "web_fetch".into());
            domains(&mut out, allowed_domains, Vec::new());
            put(&mut out, "max_uses", max_uses);
        }
        ToolKind::CodeExecution { container, files } => {
            lose(
                container.is_some() || !files.is_empty(),
                "tools.code_execution.container",
                "containers belong to the upstream that made them",
                report,
            );
            out.insert("type".into(), "code_execution_20250825".into());
            out.insert("name".into(), "code_execution".into());
        }
        ToolKind::ToolSearch if search => {
            out.insert("type".into(), "tool_search_tool_bm25_20251119".into());
            out.insert("name".into(), "tool_search_tool_bm25".into());
        }
        _ => {
            report.loss(
                "tools",
                "target has no equivalent of this hosted or built-in tool",
            );
            return Ok(None);
        }
    }
    if let Some(cache) = &cache_control {
        out.insert("cache_control".into(), claude_cache(cache));
    }
    if defer_loading == Some(true) {
        if search {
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

fn domains(out: &mut Map<String, Value>, allowed: Vec<String>, blocked: Vec<String>) {
    if !allowed.is_empty() {
        out.insert("allowed_domains".into(), allowed.into());
    }
    if !blocked.is_empty() {
        out.insert("blocked_domains".into(), blocked.into());
    }
}

/// A restricted tool set is expressed by declaring only the allowed tools.
pub(super) fn encode_choice(
    choice: Option<Choice>,
    parallel: Option<bool>,
    list: &mut Vec<Value>,
    report: &mut Report,
) -> Option<Value> {
    if list.is_empty() {
        return None;
    }
    let mut out = match choice {
        // The serial flag has no other place to go.
        None if parallel == Some(false) => json!({ "type": "auto" }),
        None => return None,
        Some(Choice::Auto) => json!({ "type": "auto" }),
        Some(Choice::None) => return Some(json!({ "type": "none" })),
        Some(Choice::Required) => json!({ "type": "any" }),
        Some(Choice::Named(tool)) => json!({ "type": "tool", "name": tool.name }),
        Some(Choice::Allowed { required, tools }) => {
            report.loss(
                "tool_choice.allowed_tools",
                "only the allowed tools are declared",
            );
            list.retain(|value| tools.iter().any(|tool| value["name"] == tool.name));
            json!({ "type": if required { "any" } else { "auto" } })
        }
    };
    if let Some(parallel) = parallel {
        out["disable_parallel_tool_use"] = (!parallel).into();
    }
    Some(out)
}
