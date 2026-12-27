//! Input items and their content parts.
use super::tools::{chosen, decode as decode_tools};
use crate::generation::{
    Report, hosted as hosted_tools,
    request::{
        Result,
        controls::{decode_breakpoint, json_bytes, part, seal, set_effort, text},
        fields::{Fields, Path},
        history::message,
        media,
        tools::{tool, tool_name},
    },
};
use gyrcora_ir::generation::{
    AgentAction, Builtin, Citation, CitationSource, ConfigurationUpdate, Content, Execution, Field,
    Item, ItemBody, Part, Reasoning, Role, Span, Thought, Tool, ToolCall, ToolInput, ToolKind,
    ToolName, ToolOutput, ToolResult, ToolSelector, Unit,
};
use gyrcora_protocol::Dialect;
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
        let found = value["type"] == "tool_search_output" && value["execution"] != "client";
        decode_item(value, &at.index(index), &mut items, report)?;
        if found && !hosted_tools::answer(&mut items) {
            items.pop();
            report.loss(
                "input.tool_search_output",
                "a search result without its call",
            );
        }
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
            let call_id = fields.get("call_id")?;
            push(match client {
                true => builtin(call_id, Builtin::ToolSearch, &arguments),
                // Its output names no call either, so any ID will do.
                false => ItemBody::ToolCall(ToolCall {
                    call_id: call_id
                        .or_else(|| id.clone())
                        .or_else(|| Some(at.to_string())),
                    tool: tool_name(hosted_tools::SEARCH.into()),
                    execution: Execution::Server,
                    input: ToolInput::Object(json_bytes(&arguments)),
                    signature: None,
                }),
            });
        }
        "tool_search_output" => {
            let client = fields.get::<String>("execution")?.as_deref() == Some("client");
            let call_id = fields.get("call_id")?;
            let tools = fields.array("tools")?;
            if client {
                let mut tools = decode_tools(tools, &at.key("tools"), report)?;
                push(result(
                    call_id,
                    Some(tool_name("tool_search".into())),
                    None,
                    ToolOutput::Found(found(&mut tools)),
                ));
                // The found tools are callable from here on.
                push(ItemBody::AddTools(tools));
            } else {
                // The provider only searches the tools that the request declares.
                let search = Some(tool_name(hosted_tools::SEARCH.into()));
                push(result(call_id, search, None, hosted_tools::found(&tools)));
            }
        }
        "local_shell_call" => {
            let call_id = fields.required("call_id")?;
            let action: Value = fields.required("action")?;
            push(builtin(Some(call_id), Builtin::LocalShell, &action));
        }
        "local_shell_call_output" => {
            let output = fields.required("output")?;
            // This item type carries the call ID in `id`.
            let call_id = fields.get("call_id")?.or_else(|| id.clone());
            push(result(call_id, None, None, ToolOutput::Text(output)));
        }
        "shell_call" => {
            // In a container of the provider the command has already run.
            let container = fields
                .take("environment")
                .is_some_and(|environment| environment["type"] != "local");
            fields.lost(
                &["input.caller"],
                "programmatic calls are not distinguished",
                report,
            );
            let call_id = fields.required("call_id")?;
            let action: Value = fields.required("action")?;
            let mut call = builtin(Some(call_id), Builtin::Shell, &action);
            if container && let ItemBody::ToolCall(call) = &mut call {
                call.execution = Execution::Server;
            }
            push(call);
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
            let call_id = fields.required("call_id")?;
            let operation: Value = fields.required("operation")?;
            push(builtin(Some(call_id), Builtin::ApplyPatch, &operation));
        }
        "apply_patch_call_output" => {
            fields.take("caller");
            let output: Option<String> = fields.get("output")?;
            push(result(
                fields.get("call_id")?,
                None,
                Some(failed),
                // Most targets have no flag for a failure.
                ToolOutput::Json(json_bytes(&json!({ "status": status, "output": output }))),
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
            let mut page = false;
            if let Some(action) = fields.take("action") {
                let at = at.key("action");
                let mut action = Fields::new(action, &at)?;
                page = action
                    .get::<String>("type")?
                    .is_some_and(|kind| kind != "search");
                queries = action.get("queries")?.unwrap_or_default();
                if queries.is_empty() {
                    queries.extend(action.get::<String>("query")?);
                }
            }
            fields.take("results");
            let name = if page { "web_fetch" } else { "web_search" };
            push(hosted(name, id.clone(), queries));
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
            let outputs = fields.array("outputs")?;
            let ran = !outputs.is_empty();
            // The gateway gives its clients at most one output, which holds the logs.
            let mut altered = outputs.len() > 1;
            for (index, output) in outputs.into_iter().enumerate() {
                let at = parent.index(index);
                let mut output = Fields::new(output, &at)?;
                match output.get::<String>("logs")? {
                    Some(text) => logs.push_str(&text),
                    None => {
                        altered = true;
                        report.loss(
                            "input.code_interpreter_call.outputs",
                            "generated images are held by the upstream",
                        );
                    }
                }
            }
            if ran {
                content.push(part(Content::CodeResult {
                    outcome: if failed { "failed" } else { "ok" }.into(),
                    output: logs,
                }));
            } else {
                report.loss(
                    "input.code_interpreter_call.outputs",
                    "code without outputs is sent without a result",
                );
            }
            if !content.is_empty() {
                push(ItemBody::Message(message(Role::Assistant, content)));
                // Without a status it no longer passes for the item that was issued.
                if altered && let Some(item) = items.last_mut() {
                    item.status = None;
                }
            }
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
        "mcp_call" => {
            let error = fields.take("error");
            let output = match (&error, fields.get("output")?) {
                (Some(error), _) => ToolOutput::Error {
                    code: None,
                    message: hosted_tools::mcp_error_text(error),
                },
                (None, Some(output)) => ToolOutput::Text(output),
                // Approval is still pending, or the call was refused.
                (None, None) => {
                    report.loss("input.mcp_call", "an MCP call without its result");
                    return Ok(());
                }
            };
            fields.take("approval_request_id");
            let tool = ToolName {
                namespace: Some(fields.required("server_label")?),
                name: fields.required("name")?,
            };
            let call_id = id.clone().or_else(|| Some(at.to_string()));
            push(ItemBody::ToolCall(ToolCall {
                call_id: call_id.clone(),
                tool,
                execution: Execution::Server,
                input: ToolInput::Arguments(fields.required::<String>("arguments")?.into()),
                signature: None,
            }));
            push(result(call_id, None, error.map(|_| true), output));
        }
        "mcp_list_tools" => {
            report.ignored(
                "input.mcp_list_tools",
                "the target lists the tools of a server itself",
            );
            return Ok(());
        }
        "mcp_approval_request" | "mcp_approval_response" => {
            report.loss(
                "input.mcp_approval",
                "the target has no approval of MCP calls",
            );
            return Ok(());
        }
        "program"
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

fn builtin(call_id: Option<String>, tool: Builtin, input: &Value) -> ItemBody {
    ItemBody::ToolCall(ToolCall {
        call_id,
        tool: tool_name(tool.name().into()),
        execution: Execution::Client,
        input: ToolInput::Builtin {
            tool,
            input: json_bytes(input),
        },
        signature: None,
    })
}

/// The tools that a search returned, which no longer wait for one.
fn found(tools: &mut [Tool]) -> Vec<ToolSelector> {
    let mut out = Vec::with_capacity(tools.len());
    let mut find = |tool: &mut Tool, namespace: Option<&String>| {
        tool.defer_loading = None;
        out.push(ToolSelector {
            class: Some(tool.kind.class()),
            tool: ToolName {
                namespace: namespace.cloned(),
                name: tool.name.clone(),
            },
        });
    };
    for tool in tools {
        match &mut tool.kind {
            ToolKind::Namespace(members) => {
                members
                    .iter_mut()
                    .for_each(|member| find(member, Some(&tool.name)));
            }
            _ => find(tool, None),
        }
    }
    out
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
) -> Result<gyrcora_ir::generation::Message> {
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
            .get::<String>("encrypted_content")?
            .filter(|data| !data.is_empty())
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
            let parent = at.key(key);
            let mut out = Vec::new();
            for (index, entry) in change.array(key)?.into_iter().enumerate() {
                let at = parent.index(index);
                let mut entry = Fields::new(entry, &at)?;
                if let Some(definition) = entry.take("definition") {
                    out.append(&mut decode_tools(vec![definition], &at, report)?);
                } else if let Some(selector) =
                    reference(entry.required("reference")?, &at.key("reference"), report)?
                {
                    let kind = ToolKind::Reference(selector);
                    out.push(tool("", kind, Execution::Unspecified));
                }
                entry.finish(report);
            }
            Result::Ok(out)
        };
        if change.has("replace") {
            replace = Field::Value(definitions("replace", &mut change)?);
        }
        add = definitions("add", &mut change)?;
        let parent = at.key("remove");
        for (index, value) in change.array("remove")?.into_iter().enumerate() {
            remove.extend(reference(value, &parent.index(index), report)?);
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

/// Nothing for a single method of an MCP server, which is not declared on its own.
fn reference(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<ToolSelector>> {
    let mut fields = Fields::new(value, at)?;
    let kind: Option<String> = fields.get("type")?;
    let method = kind.as_deref() == Some("mcp") && fields.has("name");
    let selector = chosen(kind, &mut fields)?;
    if method {
        report.loss("input.tools.mcp", "single methods of an MCP server");
        return Ok(None);
    }
    fields.finish(report);
    Ok(Some(selector))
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
) -> Result<gyrcora_ir::media::Media> {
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
    // The index of a path counts files, not text.
    let index = fields.get::<u64>("index")?;
    let target = match (range, index.filter(|_| kind == "file_citation")) {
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
            page: None,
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
        replay: None,
    }))
}
