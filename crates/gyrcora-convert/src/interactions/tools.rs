//! Tool declarations and the tool choice, in both directions.
use super::Result;
use crate::Applied as Report;
use crate::generation::request::{
    controls::{ignore, json_bytes, lose, open_json},
    fields::{Fields, Path},
    tools::{self, Choice, Declared, by_name, tool},
};
use gyrcora_ir::generation::{
    Execution, Field, Tool, ToolChoice, ToolKind, ToolName, ToolSelector,
};
use serde_json::{Value, json};

const STORE: &str = "fileSearchStores/";

pub(super) fn decode(values: Vec<Value>, at: &Path<'_>, report: &mut Report) -> Result<Vec<Tool>> {
    let mut out = Vec::new();
    for (index, value) in values.into_iter().enumerate() {
        let at = at.index(index);
        let mut fields = Fields::new(value, &at)?;
        let kind: String = fields.required("type")?;
        let decoded = decode_tool(&kind, &mut fields, report)?;
        // What was not carried is already reported for the tool as a whole.
        if let Some(tool) = decoded {
            fields.finish(report);
            out.push(tool);
        }
    }
    Ok(out)
}

fn decode_tool(kind: &str, fields: &mut Fields<'_>, report: &mut Report) -> Result<Option<Tool>> {
    let at = fields.at;
    Ok(Some(match kind {
        "function" => {
            let name: String = fields.required("name")?;
            let parameters = fields.take("parameters");
            let kind = tools::function(parameters, Field::Absent);
            let mut out = tool(name, kind, Execution::Client);
            out.description = fields.get("description")?;
            out.defer_loading = fields.get("defer_loading")?;
            fields.ignored(
                &["tools.short_description"],
                "only labels a deferred tool until it is loaded",
                report,
            );
            out
        }
        "google_search" => {
            let types: Vec<String> = fields.get("search_types")?.unwrap_or_default();
            lose(
                types.iter().any(|kind| kind != "web_search"),
                "tools.google_search.search_types",
                "the target only searches the web",
                report,
            );
            tool("web_search", tools::web_search(None), Execution::Server)
        }
        "url_context" => {
            let kind = ToolKind::WebFetch {
                max_uses: None,
                allowed_domains: Vec::new(),
            };
            tool("web_fetch", kind, Execution::Server)
        }
        "code_execution" => {
            let kind = ToolKind::CodeExecution {
                container: None,
                files: Vec::new(),
            };
            tool("code_execution", kind, Execution::Server)
        }
        "file_search" => {
            let kind = ToolKind::FileSearch {
                stores: fields.get("file_search_store_names")?.unwrap_or_default(),
                max_results: fields.get("top_k")?,
                filter: fields
                    .take("metadata_filter")
                    .map(|filter| json_bytes(&filter)),
            };
            tool("file_search", kind, Execution::Server)
        }
        "computer_use" => {
            fields.lost(
                &[
                    "tools.computer_use.excluded_predefined_functions",
                    "tools.computer_use.enable_prompt_injection_detection",
                ],
                "Gemini-only computer setting",
                report,
            );
            let kind = ToolKind::Computer {
                width: None,
                height: None,
                environment: fields.get("environment")?,
            };
            tool("computer", kind, Execution::Client)
        }
        "tool_search" => {
            if fields.get::<String>("execution")?.as_deref() == Some("client") {
                return Err(at
                    .key("execution")
                    .error("other protocols cannot ask the client to search its tools"));
            }
            tool("tool_search", ToolKind::ToolSearch, Execution::Server)
        }
        "mcp_server" => {
            report.loss(
                "tools.mcp_server",
                "the server's address and credentials are not given to another provider",
            );
            return Ok(None);
        }
        "google_maps" | "retrieval" => {
            report.loss("tools", "tool type has no counterpart in other protocols");
            return Ok(None);
        }
        _ => {
            report.unknown(&format!("tools.{kind}"));
            return Ok(None);
        }
    }))
}

/// Hosted tools are removed by their type, functions by their name.
pub(super) fn removed(
    values: Vec<Value>,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<ToolSelector>> {
    let tools = decode(values, at, report)?.into_iter();
    let selected = tools.map(|tool| ToolSelector {
        class: Some(tool.kind.class()),
        tool: ToolName {
            namespace: None,
            name: tool.name,
        },
    });
    Ok(selected.collect())
}

/// Only the validated mode promises arguments that match the schema, for the functions it
/// can call. Whether a call is required is a separate matter.
pub(super) fn decode_choice(
    value: Value,
    declared: &mut [Tool],
    at: &Path<'_>,
    report: &mut Report,
) -> Result<ToolChoice> {
    let (mode, names) = match value {
        Value::String(mode) => (Some(mode), Vec::new()),
        value => {
            let mut fields = Fields::new(value, at)?;
            let allowed = fields.take("allowed_tools").unwrap_or_else(|| json!({}));
            fields.finish(report);
            let at = at.key("allowed_tools");
            let mut allowed = Fields::new(allowed, &at)?;
            let mode = allowed.get("mode")?;
            let names: Vec<String> = allowed.get("tools")?.unwrap_or_default();
            allowed.finish(report);
            (mode, names)
        }
    };
    let mode = mode.unwrap_or_else(|| "auto".into()).to_ascii_lowercase();
    let mut names: Vec<_> = names.into_iter().map(by_name).collect();
    Ok(match mode.as_str() {
        "none" => ToolChoice::None,
        "any" if names.is_empty() => ToolChoice::Required,
        "any" if names.len() == 1 => ToolChoice::Named(names.remove(0)),
        "any" => ToolChoice::Allowed {
            required: true,
            tools: names,
        },
        "auto" | "validated" => {
            if mode == "validated" {
                for tool in declared {
                    if let ToolKind::Function { strict, .. } = &mut tool.kind
                        && (names.is_empty()
                            || names.iter().any(|allowed| allowed.tool.name == tool.name))
                    {
                        *strict = Field::Value(true);
                    }
                }
            }
            match names.is_empty() {
                true => ToolChoice::Auto,
                false => ToolChoice::Allowed {
                    required: false,
                    tools: names,
                },
            }
        }
        _ => return Err(at.error("unknown tool choice mode")),
    })
}

pub(super) struct Encoded {
    pub list: Vec<Value>,
    pub declared: Vec<Declared>,
    /// Some function asked for calls that match its schema.
    pub strict: bool,
}

pub(super) fn encode(tools: Vec<Tool>, report: &mut Report) -> Result<Encoded> {
    // Deferred functions can only be found through the server's own search.
    let search = tools.iter().any(|tool| {
        matches!(tool.kind, ToolKind::ToolSearch) && matches!(tool.execution, Execution::Server)
    });
    let mut out = Encoded {
        list: Vec::with_capacity(tools.len()),
        declared: Vec::new(),
        strict: false,
    };
    let mut loose = false;
    for tool in tools {
        ignore(
            tool.cache_control.is_some(),
            "tools.cache_control",
            "only affects cost",
            report,
        );
        let native = match tool.kind {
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
                lose(
                    response_schema.is_some(),
                    "tools.response_schema",
                    "target does not declare what a function returns",
                    report,
                );
                out.strict |= matches!(strict, Field::Value(true));
                loose |= matches!(strict, Field::Value(false));
                let name = tool.name;
                let mut native = json!({ "type": "function", "name": name });
                if let Some(description) = tool.description {
                    native["description"] = description.into();
                }
                if let Field::Value(schema) = parameters {
                    native["parameters"] = open_json(&schema, "tools.parameters")?;
                }
                if tool.defer_loading == Some(true) {
                    match search {
                        true => native["defer_loading"] = true.into(),
                        false => report.loss(
                            "tools.defer_loading",
                            "without the target's tool search the tool is declared up front",
                        ),
                    }
                }
                out.declared.push(Declared {
                    name,
                    kind: "function".into(),
                });
                native
            }
            ToolKind::WebSearch {
                allowed_domains,
                blocked_domains,
                context_size,
                max_uses,
                location,
            } => {
                lose(
                    location.is_some(),
                    "tools.web_search.user_location",
                    "target has no search location",
                    report,
                );
                if !allowed_domains.is_empty() || !blocked_domains.is_empty() {
                    return Err(crate::generation::error(
                        "tools.web_search",
                        "target cannot restrict search domains",
                    ));
                }
                lose(
                    context_size.is_some() || max_uses.is_some(),
                    "tools.web_search.limits",
                    "target has no search limits",
                    report,
                );
                json!({ "type": "google_search" })
            }
            ToolKind::WebFetch {
                max_uses,
                allowed_domains,
            } => {
                if !allowed_domains.is_empty() {
                    return Err(crate::generation::error(
                        "tools.web_fetch",
                        "target cannot restrict fetch domains",
                    ));
                }
                lose(
                    max_uses.is_some(),
                    "tools.web_fetch.max_uses",
                    "target has no fetch limit",
                    report,
                );
                json!({ "type": "url_context" })
            }
            ToolKind::CodeExecution { container, files } => {
                lose(
                    container.is_some() || !files.is_empty(),
                    "tools.code_execution.container",
                    "containers belong to the upstream that made them",
                    report,
                );
                json!({ "type": "code_execution" })
            }
            // Stores of other providers do not exist here.
            ToolKind::FileSearch {
                stores,
                max_results,
                filter,
            } if stores.iter().all(|store| store.starts_with(STORE)) => {
                let mut native =
                    json!({ "type": "file_search", "file_search_store_names": stores });
                if let Some(count) = max_results {
                    native["top_k"] = count.into();
                }
                if let Some(filter) = filter {
                    native["metadata_filter"] = open_json(&filter, "tools.file_search.filter")?;
                }
                native
            }
            ToolKind::ToolSearch if search => json!({ "type": "tool_search" }),
            _ => {
                report.loss(
                    "tools",
                    "target has no equivalent of this hosted or built-in tool",
                );
                continue;
            }
        };
        out.list.push(native);
    }
    lose(
        out.strict && loose,
        "tools.strict",
        "target validates the calls of all functions or none",
        report,
    );
    Ok(out)
}

pub(super) fn encode_choice(
    choice: Option<Choice>,
    strict: bool,
    report: &mut Report,
) -> Option<Value> {
    lose(
        !strict
            && matches!(
                choice,
                Some(Choice::Allowed {
                    required: false,
                    ..
                })
            ),
        "tool_choice.allowed_tools",
        "target validates calls when it limits which functions are optional",
        report,
    );
    // Validated mode still lets the model answer in text, unlike `any`.
    let auto = if strict { "validated" } else { "auto" };
    let allowed = |mode: &str, tools: Vec<Declared>| {
        let names: Vec<_> = tools.into_iter().map(|tool| tool.name).collect();
        json!({ "allowed_tools": { "mode": mode, "tools": names } })
    };
    Some(match choice {
        None if strict => auto.into(),
        None => return None,
        Some(Choice::Auto) => auto.into(),
        Some(Choice::None) => "none".into(),
        Some(Choice::Required) => "any".into(),
        Some(Choice::Named(tool)) => allowed("any", vec![tool]),
        Some(Choice::Allowed { required, tools }) => {
            // GenerateContent only honors a list of names in one of these two modes.
            allowed(if required { "any" } else { "validated" }, tools)
        }
    })
}
