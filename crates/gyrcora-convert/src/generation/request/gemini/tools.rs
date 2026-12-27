//! Tool declarations and function calling configuration.
use crate::generation::{
    Report, error,
    request::{
        Result,
        controls::{ignore, json_bytes, lose, open_json},
        fields::{Fields, Path, field, put},
        schema,
        tools::{self, Choice, Declared, by_name, tool},
    },
};
use gyrcora_ir::generation::{Execution, Field, Tool, ToolChoice, ToolKind};
use serde_json::{Map, Value, json};

/// Which functions can be called, and whether their arguments must match the schema. The
/// two are independent, and only `VALIDATED` promises the second.
#[derive(Default)]
pub(super) struct Calling {
    pub choice: Field<ToolChoice>,
    validated: bool,
}

impl Calling {
    fn validates(&self, function: &str) -> bool {
        self.validated
            && match &self.choice {
                Field::Value(ToolChoice::Allowed { tools, .. }) => {
                    tools.iter().any(|allowed| allowed.tool.name == function)
                }
                _ => true,
            }
    }
}

pub(super) fn decode(
    values: Vec<Value>,
    calling: &Calling,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<Tool>> {
    let mut out = Vec::new();
    for (index, value) in values.into_iter().enumerate() {
        let at = at.index(index);
        let mut fields = Fields::camel(value, &at)?;
        let parent = at.key("functionDeclarations");
        for (index, function) in fields
            .array("functionDeclarations")?
            .into_iter()
            .enumerate()
        {
            let at = parent.index(index);
            out.push(decode_function(function, calling, &at, report)?);
        }
        let mut search = fields.take("googleSearch").is_some_and(|config| {
            lose(
                config.as_object().is_some_and(|config| !config.is_empty()),
                "tools.googleSearch",
                "Google-only search filters",
                report,
            );
            true
        });
        search |= fields.take("googleSearchRetrieval").is_some();
        if search {
            out.push(tool(
                "web_search",
                tools::web_search(None),
                Execution::Server,
            ));
        }
        if fields.take("codeExecution").is_some() {
            let kind = ToolKind::CodeExecution {
                container: None,
                files: Vec::new(),
            };
            out.push(tool("code_execution", kind, Execution::Server));
        }
        if fields.take("urlContext").is_some() {
            let kind = ToolKind::WebFetch {
                max_uses: None,
                allowed_domains: Vec::new(),
            };
            out.push(tool("web_fetch", kind, Execution::Server));
        }
        if let Some(search) = fields.take("fileSearch") {
            let at = at.key("fileSearch");
            let mut search = Fields::camel(search, &at)?;
            let kind = ToolKind::FileSearch {
                stores: search.get("fileSearchStoreNames")?.unwrap_or_default(),
                max_results: search.get("topK")?,
                filter: search
                    .take("metadataFilter")
                    .map(|filter| json_bytes(&filter)),
            };
            search.finish(report);
            out.push(tool("file_search", kind, Execution::Server));
        }
        if let Some(computer) = fields.take("computerUse") {
            let kind = ToolKind::Computer {
                width: None,
                height: None,
                environment: computer
                    .get("environment")
                    .and_then(Value::as_str)
                    .map(Into::into),
            };
            out.push(tool("computer", kind, Execution::Client));
        }
        fields.lost(
            &["tools.mcpServers", "tools.googleMaps"],
            "tool type has no counterpart in other protocols",
            report,
        );
        fields.finish(report);
    }
    Ok(out)
}

fn decode_function(
    value: Value,
    calling: &Calling,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Tool> {
    let mut fields = Fields::camel(value, at)?;
    let name: String = fields.required("name")?;
    let strict = calling.validates(&name);
    let mut read = |typed: &str, raw: &str, enforced, fields: &mut Fields<'_>| {
        let raw = fields.take(raw);
        match fields.take(typed) {
            Some(value) => schema::from_gemini(value, enforced, &at.key(typed), report).map(Some),
            None => Ok(raw),
        }
    };
    let parameters = read("parameters", "parametersJsonSchema", strict, &mut fields)?;
    let response = read("response", "responseJsonSchema", false, &mut fields)?;
    let mut kind = tools::function(parameters, field(strict.then_some(true)));
    if let ToolKind::Function {
        response_schema, ..
    } = &mut kind
    {
        *response_schema = response.as_ref().map(json_bytes);
    }
    let mut out = tool(name, kind, Execution::Client);
    out.description = fields.get("description")?;
    lose(
        fields.get::<String>("behavior")?.as_deref() == Some("NON_BLOCKING"),
        "tools.functionDeclarations.behavior",
        "target tools are synchronous",
        report,
    );
    fields.finish(report);
    Ok(out)
}

pub(super) fn decode_choice(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Calling> {
    let mut config = Fields::camel(value, at)?;
    config.lost(
        &[
            "toolConfig.retrievalConfig",
            "toolConfig.includeServerSideToolInvocations",
        ],
        "Gemini-only tool setting",
        report,
    );
    let calling = config.take("functionCallingConfig");
    config.finish(report);
    let Some(calling) = calling else {
        return Ok(Calling::default());
    };
    let at = at.key("functionCallingConfig");
    let mut calling = Fields::camel(calling, &at)?;
    let mode: Option<String> = calling.get("mode")?;
    let names: Vec<String> = calling.get("allowedFunctionNames")?.unwrap_or_default();
    calling.finish(report);
    let mut names: Vec<_> = names.into_iter().map(by_name).collect();
    let validated = mode.as_deref() == Some("VALIDATED");
    let choice = match mode.as_deref() {
        None | Some("MODE_UNSPECIFIED") => return Ok(Calling::default()),
        Some("NONE") => ToolChoice::None,
        Some("ANY") if names.is_empty() => ToolChoice::Required,
        Some("ANY") if names.len() == 1 => ToolChoice::Named(names.remove(0)),
        Some("ANY") => ToolChoice::Allowed {
            required: true,
            tools: names,
        },
        Some("AUTO" | "VALIDATED") if names.is_empty() => ToolChoice::Auto,
        Some("AUTO" | "VALIDATED") => ToolChoice::Allowed {
            required: false,
            tools: names,
        },
        Some(_) => return Err(at.key("mode").error("unknown function calling mode")),
    };
    Ok(Calling {
        choice: Field::Value(choice),
        validated,
    })
}

pub(super) struct Encoded {
    pub list: Vec<Value>,
    pub declared: Vec<Declared>,
    /// Some function asked for calls that match its schema.
    pub strict: bool,
}

pub(super) fn encode(tools: Vec<Tool>, report: &mut Report) -> Result<Encoded> {
    let mut functions = Vec::new();
    let mut hosted = Vec::new();
    let mut declared = Vec::new();
    let (mut strict, mut loose) = (false, false);
    for tool in tools {
        ignore(
            tool.cache_control.is_some(),
            "tools.cache_control",
            "only affects cost",
            report,
        );
        lose(
            tool.defer_loading == Some(true),
            "tools.defer_loading",
            "deferred tools are declared up front",
            report,
        );
        match tool.kind {
            ToolKind::Function {
                parameters,
                strict: wanted,
                response_schema,
                examples,
            } => {
                lose(
                    !examples.is_empty(),
                    "tools.examples",
                    "target has no tool input examples",
                    report,
                );
                strict |= matches!(wanted, Field::Value(true));
                loose |= matches!(wanted, Field::Value(false));
                let name = tool.name;
                let mut out = Map::new();
                out.insert("name".into(), name.clone().into());
                // Gemini requires a description, even an empty one.
                let description = tool.description.unwrap_or_default();
                out.insert("description".into(), description.into());
                if let Field::Value(schema) = parameters {
                    let schema = open_json(&schema, "tools.parameters")?;
                    out.insert("parametersJsonSchema".into(), schema);
                }
                let response = response_schema
                    .map(|schema| open_json(&schema, "tools.response_schema"))
                    .transpose()?;
                put(&mut out, "responseJsonSchema", response);
                functions.push(Value::Object(out));
                declared.push(Declared {
                    name,
                    kind: String::new(),
                });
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
                    return Err(error(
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
                hosted.push(json!({ "googleSearch": {} }));
            }
            ToolKind::WebFetch {
                max_uses,
                allowed_domains,
            } => {
                if !allowed_domains.is_empty() {
                    return Err(error(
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
                hosted.push(json!({ "urlContext": {} }));
            }
            ToolKind::CodeExecution { container, files } => {
                lose(
                    container.is_some() || !files.is_empty(),
                    "tools.code_execution.container",
                    "containers belong to the upstream that made them",
                    report,
                );
                hosted.push(json!({ "codeExecution": {} }));
            }
            _ => report.loss(
                "tools",
                "target has no equivalent of this hosted or built-in tool",
            ),
        }
    }
    lose(
        strict && loose,
        "tools.strict",
        "target validates the calls of all functions or none",
        report,
    );
    let mut list = Vec::with_capacity(hosted.len() + 1);
    if !functions.is_empty() {
        list.push(json!({ "functionDeclarations": functions }));
    }
    list.append(&mut hosted);
    Ok(Encoded {
        list,
        declared,
        strict,
    })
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
    // Validated mode still lets the model answer in text, unlike `ANY`.
    let auto = if strict { "VALIDATED" } else { "AUTO" };
    let names =
        |tools: Vec<Declared>| -> Vec<String> { tools.into_iter().map(|tool| tool.name).collect() };
    let config = match choice {
        None if strict => json!({ "mode": auto }),
        None => return None,
        Some(Choice::Auto) => json!({ "mode": auto }),
        Some(Choice::None) => json!({ "mode": "NONE" }),
        Some(Choice::Required) => json!({ "mode": "ANY" }),
        Some(Choice::Named(tool)) => {
            json!({ "mode": "ANY", "allowedFunctionNames": [tool.name] })
        }
        Some(Choice::Allowed { required, tools }) => json!({
            // Names are only accepted together with one of these two modes.
            "mode": if required { "ANY" } else { "VALIDATED" },
            "allowedFunctionNames": names(tools)
        }),
    };
    Some(json!({ "functionCallingConfig": config }))
}
