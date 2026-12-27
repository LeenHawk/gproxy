//! Steps of the model and its tools, which requests replay and responses return.
use super::{Result, content};
use crate::Applied as Report;
use crate::generation::request::{
    controls::{json_bytes, part, seal, text},
    fields::{Fields, Path},
    history::{item, message},
    tools::tool_name,
};
use gyrcora_ir::generation::{
    Content, Execution, Item, ItemBody, Part, Role, Sealed, Thought, ToolCall, ToolInput, ToolName,
    ToolOutput, ToolResult,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

/// Read a step the model produced. Return the fields of any other step.
pub(super) fn decode<'a>(
    value: Value,
    at: &'a Path<'a>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<Option<(String, Fields<'a>)>> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    fields.take("status");
    match kind.as_str() {
        "model_output" => {
            let parts = fields.array("content")?;
            let parts = content::decode_all(parts, &at.key("content"), report)?;
            if !parts.is_empty() {
                items.push(item(ItemBody::Message(message(Role::Assistant, parts))));
            }
        }
        "thought" => {
            let encrypted = signature(&mut fields)?;
            let text = summary(fields.array("summary")?, at, report)?;
            if encrypted.is_some() || !text.is_empty() {
                items.push(item(ItemBody::Reasoning(Thought {
                    text,
                    summary: Vec::new(),
                    encrypted,
                    redacted: None,
                })));
            }
        }
        "function_call" => {
            let signature = signature(&mut fields)?;
            items.push(item(ItemBody::ToolCall(ToolCall {
                call_id: Some(fields.required("id")?),
                tool: tool_name(fields.required("name")?),
                execution: Execution::Client,
                input: ToolInput::Object(json_bytes(&arguments(&mut fields)?)),
                signature,
            })));
        }
        _ => {
            let Some(part) = hosted(&kind, &mut fields, report)? else {
                return Ok(Some((kind, fields)));
            };
            attach(items, part);
        }
    }
    fields.finish(report);
    Ok(None)
}

/// A hosted tool's result stays in the same message as its call.
fn attach(items: &mut Vec<Item>, part: Part) {
    if let Some(Item {
        body: ItemBody::Message(message),
        ..
    }) = items.last_mut()
        && matches!(message.role, Role::Assistant)
    {
        message.content.push(part);
        return;
    }
    let parts = vec![part];
    items.push(item(ItemBody::Message(message(Role::Assistant, parts))));
}

/// Thought summaries are the only readable thinking, so they are read as Gemini's
/// thought parts are.
pub(super) fn summary(
    values: Vec<Value>,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<String>> {
    let mut texts = Vec::new();
    for part in content::decode_all(values, &at.key("summary"), report)? {
        match part.body {
            Content::Text(text) if text.is_empty() => {}
            Content::Text(text) => texts.push(text),
            _ => report.loss("thought.summary", "only the text of a summary is carried"),
        }
    }
    Ok(texts)
}

pub(super) fn signature(fields: &mut Fields<'_>) -> Result<Option<Sealed>> {
    let signature: Option<String> = fields.get("signature")?;
    Ok(signature
        .filter(|signature| !signature.is_empty())
        .map(|signature| seal(Dialect::Gemini, signature)))
}

fn arguments(fields: &mut Fields<'_>) -> Result<Value> {
    let arguments = fields.take("arguments").unwrap_or_else(|| json!({}));
    match arguments.is_object() {
        true => Ok(arguments),
        false => Err(fields.at.key("arguments").error("expected an object")),
    }
}

fn strings(value: &Value) -> Vec<String> {
    let values = value.as_array().into_iter().flatten();
    values
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Activity of the tools Google runs itself.
fn hosted(kind: &str, fields: &mut Fields<'_>, report: &mut Report) -> Result<Option<Part>> {
    let at = fields.at;
    let name = match kind {
        "code_execution_call" | "code_execution_result" => "code_execution",
        "google_search_call" | "google_search_result" => "web_search",
        "url_context_call" | "url_context_result" => "web_fetch",
        "file_search_call" | "file_search_result" => "file_search",
        "google_maps_call" | "google_maps_result" => "google_maps",
        "mcp_server_tool_call" | "mcp_server_tool_result" => "",
        _ => return Ok(None),
    };
    let tool = match name {
        "" => ToolName {
            namespace: Some(fields.get("server_name")?.unwrap_or_default()),
            name: fields.get("name")?.unwrap_or_default(),
        },
        name => tool_name(name.to_owned()),
    };
    let signature = signature(fields)?;
    if kind.ends_with("_call") {
        let call_id = fields.get("id")?;
        let arguments = arguments(fields)?;
        fields.take("search_type");
        if name == "code_execution" {
            let mut out = part(Content::ExecutableCode {
                language: arguments["language"].as_str().unwrap_or("python").into(),
                code: arguments["code"].as_str().unwrap_or_default().into(),
            });
            out.signature = signature;
            return Ok(Some(out));
        }
        let input = match name {
            "web_search" | "file_search" | "google_maps" => ToolInput::Search {
                queries: strings(&arguments["queries"]),
            },
            "web_fetch" => {
                let urls = strings(&arguments["urls"]);
                let mut input = json!({ "url": urls.first() });
                if urls.len() > 1 {
                    input["urls"] = urls.into();
                }
                ToolInput::Object(json_bytes(&input))
            }
            _ => ToolInput::Object(json_bytes(&arguments)),
        };
        return Ok(Some(part(Content::ToolCall(ToolCall {
            call_id,
            tool,
            execution: Execution::Server,
            input,
            signature,
        }))));
    }

    let call_id = fields.get("call_id")?;
    let is_error: Option<bool> = fields.get("is_error")?;
    let result = fields.take("result").unwrap_or_default();
    if name == "code_execution" {
        let failed = is_error == Some(true);
        let mut out = part(Content::CodeResult {
            outcome: if failed { "failed" } else { "ok" }.into(),
            output: match result {
                Value::String(output) => output,
                Value::Null => String::new(),
                other => other.to_string(),
            },
        });
        out.signature = signature;
        return Ok(Some(out));
    }
    let output = match name {
        "web_search" => search_results(result, report),
        "" => content::decode_result(result, &at.key("result"), report)?,
        _ => ToolOutput::Json(json_bytes(&result)),
    };
    Ok(Some(part(Content::ToolResult(ToolResult {
        call_id,
        tool: Some(tool),
        is_error,
        output,
        signature,
    }))))
}

fn search_results(result: Value, report: &mut Report) -> ToolOutput {
    let results = match result {
        Value::Array(results) => results,
        _ => Vec::new(),
    };
    let mut parts = Vec::new();
    for result in results {
        if result.get("search_suggestions").is_some() {
            report.loss(
                "google_search_result.search_suggestions",
                "the suggestion widget is only available natively",
            );
        }
        let Some(url) = result["url"].as_str() else {
            continue;
        };
        let snippet = result["snippet"].as_str().filter(|text| !text.is_empty());
        parts.push(part(Content::SearchResult {
            title: result["title"].as_str().unwrap_or_default().into(),
            source: url.into(),
            content: snippet.map(text).into_iter().collect(),
            encrypted: None,
        }));
    }
    ToolOutput::Parts(parts)
}

pub(super) fn sign(mut step: Value, signature: Option<String>) -> Value {
    if let Some(signature) = signature {
        step["signature"] = signature.into();
    }
    step
}

pub(super) fn thought(texts: impl IntoIterator<Item = String>) -> Value {
    let summary: Vec<_> = texts
        .into_iter()
        .filter(|text| !text.is_empty())
        .map(|text| json!({ "type": "text", "text": text }))
        .collect();
    match summary.is_empty() {
        true => json!({ "type": "thought" }),
        false => json!({ "type": "thought", "summary": summary }),
    }
}

/// The API runs Python and Bash. Other languages cannot be named.
pub(super) fn code(id: &str, language: String, code: String) -> Option<Value> {
    matches!(language.as_str(), "python" | "bash").then(|| {
        json!({
            "type": "code_execution_call", "id": id,
            "arguments": { "language": language, "code": code },
        })
    })
}

pub(super) fn code_result(id: &str, outcome: &str, output: String) -> Value {
    json!({
        "type": "code_execution_result", "call_id": id, "result": output,
        "is_error": outcome != "ok",
    })
}
