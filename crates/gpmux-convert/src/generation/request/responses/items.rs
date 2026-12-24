//! Input items and their content parts.
use super::tools::decode as decode_tools;
use crate::generation::{
    Report,
    request::{
        Result,
        controls::{decode_breakpoint, json_bytes, part, seal, set_effort, text},
        fields::{Fields, Path},
        history::message,
        media,
        tools::tool_name,
    },
};
use gpmux_ir::generation::{
    AgentAction, Citation, CitationSource, ConfigurationUpdate, Content, Execution, Field, Item,
    ItemBody, Part, Reasoning, Role, Span, Thought, ToolCall, ToolInput, ToolName, ToolOutput,
    ToolResult, Unit,
};
use gpmux_protocol::Dialect;
use serde_json::{Value, json};

pub(super) fn decode_items(input: Value, at: &Path<'_>, report: &mut Report) -> Result<Vec<Item>> {
    let values = match input {
        Value::String(input) => {
            return Ok(vec![Item {
                id: None,
                status: None,
                body: ItemBody::Message(message(Role::User, vec![text(input)])),
            }]);
        }
        Value::Array(values) => values,
        _ => return Err(at.error("expected text or input items")),
    };
    let mut items = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        decode_item(value, &at.index(index), &mut items, report)?;
    }
    Ok(items)
}

fn decode_item(
    value: Value,
    at: &Path<'_>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::new(value, at)?;
    let kind: Option<String> = fields.get("type")?;
    let id: Option<String> = fields.get("id")?;
    let status: Option<String> = fields.get("status")?;
    let agent = match fields.take("agent") {
        Some(Value::Object(mut agent)) => match agent.remove("agent_name") {
            Some(Value::String(name)) => Some(name),
            _ => None,
        },
        _ => None,
    };
    let failed = status.as_deref() == Some("failed");
    let mut push = |body: ItemBody| {
        items.push(Item {
            id: id.clone(),
            status: status.clone(),
            body,
        });
    };
    match kind.as_deref().unwrap_or("message") {
        "message" => push(ItemBody::Message(decode_message(&mut fields, report)?)),
        "reasoning" => push(ItemBody::Reasoning(decode_reasoning(&mut fields, report)?)),
        kind @ ("function_call" | "custom_tool_call") => {
            let input = if kind == "custom_tool_call" {
                ToolInput::Text(fields.required("input")?)
            } else {
                ToolInput::Arguments(fields.required::<String>("arguments")?.into())
            };
            let tool = ToolName {
                namespace: fields.get("namespace")?,
                name: fields.required("name")?,
            };
            fields.lost(
                &["input.caller", "input.async"],
                "programmatic and asynchronous calls are not distinguished",
                report,
            );
            push(call(fields.required("call_id")?, tool, input));
        }
        "function_call_output" | "custom_tool_call_output" => {
            let namespace = fields.get("namespace")?;
            let tool = fields.get("name")?.map(|name| ToolName { namespace, name });
            fields.lost(
                &["input.caller"],
                "programmatic calls are not distinguished",
                report,
            );
            let output = match fields.take("output") {
                None => ToolOutput::Text(String::new()),
                Some(Value::String(output)) => ToolOutput::Text(output),
                Some(output) => ToolOutput::Parts(parts(output, &at.key("output"), report)?),
            };
            push(result(fields.get("call_id")?, tool, None, output));
        }
        "item_reference" => {
            let id = id
                .clone()
                .ok_or_else(|| at.key("id").error("required field is missing"))?;
            push(ItemBody::Reference(id));
        }
        "compaction" => {
            let data = fields.required("encrypted_content")?;
            push(ItemBody::Compaction {
                summary: None,
                encrypted: Some(seal(Dialect::OpenAiResponses, data)),
            });
        }
        "compaction_trigger" => push(ItemBody::CompactionTrigger),
        "additional_tools" => {
            fields.take("role");
            let tools = fields.array("tools")?;
            push(ItemBody::AddTools(decode_tools(
                tools,
                &at.key("tools"),
                report,
            )?));
        }
        "configuration_update" => decode_configuration(&mut fields, agent, &mut push, report)?,
        "multi_agent_call" => push(ItemBody::AgentCall {
            agent,
            action: agent_action(&mut fields)?,
            call_id: fields.required("call_id")?,
            arguments: fields.required::<String>("arguments")?.into(),
        }),
        "multi_agent_call_output" => {
            let output = fields.take("output").unwrap_or_default();
            push(ItemBody::AgentResult {
                agent,
                action: agent_action(&mut fields)?,
                call_id: fields.required("call_id")?,
                content: parts(output, &at.key("output"), report)?,
            });
        }
        "agent_message" => {
            let content = fields.take("content").unwrap_or_default();
            push(ItemBody::AgentMessage {
                author: fields.required("author")?,
                recipient: fields.required("recipient")?,
                content: parts(content, &at.key("content"), report)?,
            });
        }
        "tool_search_call" => {
            let client = fields.get::<String>("execution")?.as_deref() == Some("client");
            let arguments = fields.take("arguments").unwrap_or_else(|| json!({}));
            if client {
                push(ItemBody::ToolCall(ToolCall {
                    call_id: fields.get("call_id")?,
                    tool: tool_name("tool_search".into()),
                    execution: Execution::Client,
                    input: ToolInput::Object(json_bytes(&arguments)),
                    signature: None,
                }));
            } else {
                fields.take("call_id");
                report.loss(
                    "input.tool_search_call",
                    "hosted tool search is not replayed",
                );
            }
        }
        "tool_search_output" => {
            let client = fields.get::<String>("execution")?.as_deref() == Some("client");
            let call_id = fields.get("call_id")?;
            let tools = fields.array("tools")?;
            let tools = decode_tools(tools, &at.key("tools"), report)?;
            if client {
                let names: Vec<_> = tools.iter().map(|tool| tool.name.as_str()).collect();
                push(result(
                    call_id,
                    Some(tool_name("tool_search".into())),
                    None,
                    ToolOutput::Json(json_bytes(&json!({ "tools": names }))),
                ));
            }
            // The found tools are callable from here on.
            push(ItemBody::AddTools(tools));
        }
        "local_shell_call" => {
            let at = at.key("action");
            let mut action = Fields::new(fields.required("action")?, &at)?;
            action.take("type");
            let mut input = json!({ "command": action.array("command")? });
            for key in ["env", "timeout_ms", "user", "working_directory"] {
                if let Some(value) = action.take(key) {
                    input[key] = value;
                }
            }
            action.finish(report);
            push(call(
                fields.required("call_id")?,
                tool_name("local_shell".into()),
                ToolInput::Object(json_bytes(&input)),
            ));
        }
        "local_shell_call_output" => {
            let output = fields.required("output")?;
            // This item type carries the call ID in `id`.
            let call_id = fields.get("call_id")?.or_else(|| id.clone());
            push(result(call_id, None, None, ToolOutput::Text(output)));
        }
        "shell_call" => {
            let at = at.key("action");
            let mut action = Fields::new(fields.required("action")?, &at)?;
            let commands = action.required("commands")?;
            action.lost(
                &["input.action.timeout_ms", "input.action.max_output_length"],
                "limits of an earlier shell call",
                report,
            );
            action.finish(report);
            fields.lost(
                &["input.caller", "input.environment"],
                "environment of an earlier shell call",
                report,
            );
            push(call(
                fields.required("call_id")?,
                tool_name("shell".into()),
                ToolInput::Shell {
                    commands,
                    environment: Default::default(),
                },
            ));
        }
        "shell_call_output" => {
            fields.lost(
                &["input.caller", "input.max_output_length"],
                "limits of an earlier shell call",
                report,
            );
            let output = Value::Array(fields.array("output")?);
            push(result(
                fields.get("call_id")?,
                None,
                None,
                ToolOutput::Json(json_bytes(&output)),
            ));
        }
        "apply_patch_call" => {
            fields.take("caller");
            let operation: Value = fields.required("operation")?;
            push(call(
                fields.required("call_id")?,
                tool_name("apply_patch".into()),
                ToolInput::Object(json_bytes(&operation)),
            ));
        }
        "apply_patch_call_output" => {
            fields.take("caller");
            let output: Option<String> = fields.get("output")?;
            push(result(
                fields.get("call_id")?,
                None,
                Some(failed),
                ToolOutput::Text(output.unwrap_or_default()),
            ));
        }
        "computer_call" => {
            fields.lost(
                &["input.pending_safety_checks"],
                "computer safety checks are not carried across protocols",
                report,
            );
            let mut actions = fields.array("actions")?;
            actions.extend(fields.take("action"));
            push(call(
                fields.required("call_id")?,
                tool_name("computer".into()),
                ToolInput::Object(json_bytes(&json!({ "actions": actions }))),
            ));
        }
        "computer_call_output" => {
            fields.lost(
                &["input.acknowledged_safety_checks"],
                "computer safety checks are not carried across protocols",
                report,
            );
            let at = at.key("output");
            let output = decode_part(fields.required("output")?, &at, report)?;
            push(result(
                fields.get("call_id")?,
                None,
                None,
                ToolOutput::Parts(vec![output]),
            ));
        }
        "web_search_call" => {
            let mut queries = Vec::new();
            if let Some(action) = fields.take("action") {
                let at = at.key("action");
                let mut action = Fields::new(action, &at)?;
                queries = action.get("queries")?.unwrap_or_default();
                if queries.is_empty() {
                    queries.extend(action.get::<String>("query")?);
                }
            }
            fields.take("results");
            push(hosted("web_search", id.clone(), queries));
        }
        "file_search_call" => {
            let queries = fields.get("queries")?.unwrap_or_default();
            fields.take("results");
            push(hosted("file_search", id.clone(), queries));
        }
        "code_interpreter_call" => {
            fields.take("container_id");
            let mut content = Vec::new();
            if let Some(code) = fields.get("code")? {
                content.push(part(Content::ExecutableCode {
                    language: "python".into(),
                    code,
                }));
            }
            let mut logs = String::new();
            let parent = at.key("outputs");
            for (index, output) in fields.array("outputs")?.into_iter().enumerate() {
                let at = parent.index(index);
                let mut output = Fields::new(output, &at)?;
                match output.get::<String>("logs")? {
                    Some(text) => logs.push_str(&text),
                    None => report.loss(
                        "input.code_interpreter_call.outputs",
                        "generated images are held by the upstream",
                    ),
                }
            }
            content.push(part(Content::CodeResult {
                outcome: if failed { "failed" } else { "ok" }.into(),
                output: logs,
            }));
            push(ItemBody::Message(message(Role::Assistant, content)));
        }
        "image_generation_call" => {
            let format: Option<String> = fields.get("output_format")?;
            fields.ignored(
                &[
                    "input.error",
                    "input.action",
                    "input.background",
                    "input.quality",
                    "input.revised_prompt",
                    "input.size",
                ],
                "settings of an earlier image",
                report,
            );
            if let Some(data) = fields.get::<String>("result")? {
                let mime = format!("image/{}", format.as_deref().unwrap_or("png"));
                let image = media::from_base64(Some(mime), &data, &at.key("result"))?;
                let image = Content::Media(Box::new(media::attachment(image)));
                push(ItemBody::Message(message(
                    Role::Assistant,
                    vec![part(image)],
                )));
            }
        }
        "mcp_call"
        | "mcp_list_tools"
        | "mcp_approval_request"
        | "mcp_approval_response"
        | "program"
        | "program_output"
        | "clock_call"
        | "clock_call_output"
        | "reasoning_deadline"
        | "current_time_reminder"
        | "video_metadata_call"
        | "video_metadata_call_output"
        | "video_read_call"
        | "video_read_call_output" => {
            report.loss("input", "hosted tool history cannot be replayed elsewhere");
            return Ok(());
        }
        _ => return Err(at.key("type").error("unknown input item")),
    }
    fields.finish(report);
    Ok(())
}

fn call(call_id: String, tool: ToolName, input: ToolInput) -> ItemBody {
    ItemBody::ToolCall(ToolCall {
        call_id: Some(call_id),
        tool,
        execution: Execution::Client,
        input,
        signature: None,
    })
}

fn hosted(name: &str, id: Option<String>, queries: Vec<String>) -> ItemBody {
    ItemBody::ToolCall(ToolCall {
        call_id: id,
        tool: tool_name(name.into()),
        execution: Execution::Server,
        input: ToolInput::Search { queries },
        signature: None,
    })
}

fn result(
    call_id: Option<String>,
    tool: Option<ToolName>,
    is_error: Option<bool>,
    output: ToolOutput,
) -> ItemBody {
    ItemBody::ToolResult(ToolResult {
        call_id,
        tool,
        is_error,
        output,
        signature: None,
    })
}

fn agent_action(fields: &mut Fields<'_>) -> Result<AgentAction> {
    let action: String = fields.required("action")?;
    Ok(match action.as_str() {
        "spawn_agent" => AgentAction::Spawn,
        "interrupt_agent" => AgentAction::Interrupt,
        "list_agents" => AgentAction::List,
        "send_message" => AgentAction::SendMessage,
        "followup_task" => AgentAction::FollowUp,
        "wait_agent" => AgentAction::Wait,
        _ => return Err(fields.at.key("action").error("unknown agent action")),
    })
}

fn decode_message(
    fields: &mut Fields<'_>,
    report: &mut Report,
) -> Result<gpmux_ir::generation::Message> {
    let role: String = fields.required("role")?;
    let role = match role.as_str() {
        "user" => Role::User,
        "assistant" => Role::Assistant,
        "system" => Role::System,
        "developer" => Role::Developer,
        _ => return Err(fields.at.key("role").error("unknown message role")),
    };
    let content = fields.take("content").unwrap_or_default();
    let mut message = message(role, parts(content, &fields.at.key("content"), report)?);
    message.phase = fields.get("phase")?;
    Ok(message)
}

fn decode_reasoning(fields: &mut Fields<'_>, report: &mut Report) -> Result<Thought> {
    let mut texts = |key: &str| -> Result<Vec<String>> {
        let parent = fields.at.key(key);
        fields
            .array(key)?
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let at = parent.index(index);
                let mut part = Fields::new(value, &at)?;
                part.take("type");
                let text = part.required("text")?;
                part.finish(report);
                Ok(text)
            })
            .collect()
    };
    Ok(Thought {
        summary: texts("summary")?,
        text: texts("content")?,
        encrypted: fields
            .get("encrypted_content")?
            .map(|data| seal(Dialect::OpenAiResponses, data)),
        redacted: None,
    })
}

fn decode_configuration(
    fields: &mut Fields<'_>,
    agent: Option<String>,
    push: &mut impl FnMut(ItemBody),
    report: &mut Report,
) -> Result<()> {
    let at = fields.at;
    fields.lost(
        &["input.text"],
        "output changes within the history are not carried",
        report,
    );
    let mut reasoning = Field::Absent;
    if let Some(change) = fields.take("reasoning") {
        let at = at.key("reasoning");
        let mut change = Fields::new(change, &at)?;
        let mut out = Reasoning::default();
        set_effort(&mut out, change.take("effort"), &at.key("effort"))?;
        change.lost(
            &["input.reasoning.experimental"],
            "OpenAI-only reasoning control",
            report,
        );
        change.finish(report);
        reasoning = Field::Value(out);
    }
    let mut replace = Field::Absent;
    let (mut add, mut remove) = (Vec::new(), Vec::new());
    if let Some(change) = fields.take("tools") {
        let at = at.key("tools");
        let mut change = Fields::new(change, &at)?;
        let mut definitions = |key: &str, change: &mut Fields<'_>| {
            let mut out = Vec::new();
            for entry in change.array(key)? {
                match entry {
                    Value::Object(mut entry) if entry.contains_key("definition") => {
                        out.extend(entry.remove("definition"));
                    }
                    // A reference restores a tool that the request already declares.
                    _ => report.loss(
                        "input.tools.reference",
                        "tool references within the history are not resolved",
                    ),
                }
            }
            decode_tools(out, &at.key(key), report)
        };
        if change.has("replace") {
            replace = Field::Value(definitions("replace", &mut change)?);
        }
        add = definitions("add", &mut change)?;
        for reference in change.array("remove")? {
            if let Some(name) = reference.get("name").and_then(Value::as_str) {
                remove.push(name.to_owned());
            }
        }
        change.finish(report);
    }
    if !matches!((&reasoning, &replace), (Field::Absent, Field::Absent)) {
        push(ItemBody::Configuration(Box::new(ConfigurationUpdate {
            agent,
            reasoning,
            output: Field::Absent,
            tools: replace,
        })));
    }
    if !remove.is_empty() {
        push(ItemBody::RemoveTools(remove));
    }
    if !add.is_empty() {
        push(ItemBody::AddTools(add));
    }
    Ok(())
}

fn parts(content: Value, at: &Path<'_>, report: &mut Report) -> Result<Vec<Part>> {
    match content {
        Value::Null => Ok(Vec::new()),
        Value::String(value) => Ok(vec![text(value)]),
        Value::Array(parts) => parts
            .into_iter()
            .enumerate()
            .map(|(index, value)| decode_part(value, &at.index(index), report))
            .collect(),
        _ => Err(at.error("expected text or content parts")),
    }
}

pub(super) fn decode_part(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Part> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let mut out = part(match kind.as_str() {
        "input_text" | "output_text" | "text" => Content::Text(fields.required("text")?),
        "refusal" => Content::Refusal(fields.required("refusal")?),
        "summary_text" => Content::Reasoning(Thought {
            text: Vec::new(),
            summary: vec![fields.required("text")?],
            encrypted: None,
            redacted: None,
        }),
        "reasoning_text" => Content::Reasoning(Thought {
            text: vec![fields.required("text")?],
            summary: Vec::new(),
            encrypted: None,
            redacted: None,
        }),
        "input_image" | "computer_screenshot" => {
            let url = fields.get("image_url")?;
            let id = fields.get("file_id")?;
            let source = source(url, id, media::ANY_IMAGE, at)?;
            let mut image = media::attachment(source);
            image.detail = fields.get("detail")?;
            Content::Media(Box::new(image))
        }
        "input_audio" => {
            let url = fields.get("audio_url")?;
            let id = fields.get("file_id")?;
            let format = fields.take("format");
            let mime = format
                .as_ref()
                .and_then(|format| format.get("type"))
                .and_then(Value::as_str)
                .unwrap_or(media::ANY_AUDIO);
            Content::Media(Box::new(media::attachment(source(url, id, mime, at)?)))
        }
        "input_file" => {
            let filename: Option<String> = fields.get("filename")?;
            let mime = filename.as_deref().and_then(media::type_of_name);
            let data: Option<String> = fields.get("file_data")?;
            let url: Option<String> = fields.get("file_url")?;
            let id: Option<String> = fields.get("file_id")?;
            let source = match (data, url, id) {
                (Some(data), _, _) if !data.starts_with("data:") => {
                    media::from_base64(mime.map(Into::into), &data, at)?
                }
                (Some(url), _, _) | (None, Some(url), _) => media::from_url(url, mime, at)?,
                (None, None, Some(id)) => media::file_id(id, mime),
                (None, None, None) => return Err(at.error("the file has no source")),
            };
            let mut file = media::attachment(source);
            file.filename = filename;
            file.detail = fields.get("detail")?;
            Content::Media(Box::new(file))
        }
        "input_video_reference" => {
            fields.take("execution");
            let id: Option<String> = fields.get("video_id")?;
            let id = id
                .or(fields.get("file_id")?)
                .ok_or_else(|| at.error("the video has no source"))?;
            Content::Media(Box::new(media::attachment(media::file_id(
                id,
                Some(media::ANY_VIDEO),
            ))))
        }
        _ => return Err(at.key("type").error("content type cannot be converted")),
    });
    let parent = at.key("annotations");
    for (index, annotation) in fields.array("annotations")?.into_iter().enumerate() {
        out.citations
            .extend(citation(annotation, &parent.index(index), report)?);
    }
    fields.ignored(
        &["input.content.logprobs"],
        "log probabilities of earlier output",
        report,
    );
    out.cache_control = decode_breakpoint(&mut fields, report)?;
    fields.finish(report);
    Ok(out)
}

fn source(
    url: Option<String>,
    id: Option<String>,
    mime: &str,
    at: &Path<'_>,
) -> Result<gpmux_ir::media::Media> {
    match (url, id) {
        (Some(url), _) => media::from_url(url, Some(mime), at),
        (None, Some(id)) => Ok(media::file_id(id, Some(mime))),
        (None, None) => Err(at.error("the media has no source")),
    }
}

fn citation(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<Citation>> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let range = (fields.get("start_index")?, fields.get("end_index")?);
    let target = match (range, fields.get::<u64>("index")?) {
        ((Some(start), Some(end)), _) => Some(Span {
            start,
            end,
            unit: Unit::Character,
        }),
        // File citations only mark an insertion point.
        (_, Some(index)) => Some(Span {
            start: index,
            end: index,
            unit: Unit::Character,
        }),
        _ => None,
    };
    let source = match kind.as_str() {
        "url_citation" => CitationSource::Url {
            url: fields.required("url")?,
            title: fields.get("title")?,
        },
        "file_citation" | "container_file_citation" | "file_path" => CitationSource::File {
            id: fields.required("file_id")?,
            filename: fields.get("filename")?,
            container: fields.get("container_id")?,
        },
        _ => {
            report.loss("input.content.annotations", "unknown citation type");
            return Ok(None);
        }
    };
    fields.finish(report);
    Ok(Some(Citation {
        target,
        source,
        quoted_text: None,
    }))
}
