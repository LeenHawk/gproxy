//! Responses output is an ordered list of items. The rest of the body mostly repeats
//! the request.
use super::{
    Report, Result,
    chat::decode_logprob,
    error,
    fields::Fields,
    items::{
        self, call, created_at, hosted, json_bytes, message, name, part, result, seal, text,
        thought,
    },
    media, usage,
};
use crate::generation::hosted as hosted_tools;
use gyrcora_ir::generation::{
    Builtin, Citation, CitationSource, Content, Execution, Finish, Item, ItemBody, Logprob, Output,
    Part, Span, Status, Thought, ToolInput, ToolName, ToolOutput, ToolResult, Unit,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn decode(body: Value, report: &mut Report) -> Result<Output> {
    let mut body = Fields::new(body, "response")?;
    let mut items = Vec::new();
    let mut logprobs = Vec::new();
    for item in body.list("output")? {
        items.extend(decode_item(item, &mut logprobs, report)?);
        hosted_tools::answer(&mut items);
    }
    let reason = match body.object("incomplete_details", "incomplete_details")? {
        Some(mut details) => details.string("reason")?,
        None => None,
    };
    let status = body.string("status")?;
    let (status, finish) = match status.as_deref() {
        Some("completed") | None => (Status::Completed, Some(Finish::EndTurn)),
        Some("incomplete") => {
            let finish = match reason.as_deref() {
                Some("max_output_tokens") => Finish::TokenLimit,
                Some("content_filter") => Finish::Safety,
                other => Finish::Other(other.unwrap_or("incomplete").into()),
            };
            (Status::Incomplete { reason }, Some(finish))
        }
        Some("failed") => {
            let message = "the upstream response failed without details";
            let failure = gyrcora_ir::generation::GenerationError {
                code: None,
                message: message.into(),
                parameter: None,
            };
            (Status::Failed(failure), None)
        }
        Some("cancelled") => (Status::Cancelled, None),
        Some("queued") => (Status::Queued, None),
        Some("in_progress") => (Status::InProgress, None),
        Some(_) => return Err(error("response.status", "unknown status")),
    };
    let mut candidate = items::candidate(0, items, Finish::EndTurn);
    candidate.finish = finish;
    candidate.logprobs = logprobs;
    let output = Output {
        id: body.string("id")?,
        model: body.string("model")?,
        created_at: created_at(body.take("created_at")),
        status: Some(status),
        candidates: vec![candidate],
        usage: usage::decode(Dialect::OpenAiResponses, body.take("usage"), report)?,
        service_tier: body.string("service_tier")?,
        ..Output::default()
    };
    body.lost(
        &["moderation", "tool_usage", "input_transformations"],
        "has no equivalent in other protocols",
        report,
    );
    body.ignored(
        &["access_programs", "prompt_cache_diagnostics"],
        "does not affect the answer",
        report,
    );
    body.skip(&[
        "object",
        "error",
        "background",
        "completed_at",
        "conversation",
        "frequency_penalty",
        "image",
        "instructions",
        "max_output_tokens",
        "max_tool_calls",
        "metadata",
        "output_text",
        "parallel_tool_calls",
        "presence_penalty",
        "previous_response_id",
        "prompt",
        "prompt_cache_key",
        "prompt_cache_options",
        "prompt_cache_retention",
        "reasoning",
        "safety_identifier",
        "store",
        "temperature",
        "text",
        "tool_choice",
        "tools",
        "top_logprobs",
        "top_p",
        "truncation",
        "user",
    ]);
    body.finish(report);
    Ok(output)
}

/// One native item becomes at most one IR item. Hosted tools keep their result in the
/// same message as the call.
fn decode_item(
    value: Value,
    logprobs: &mut Vec<Logprob>,
    report: &mut Report,
) -> Result<Option<Item>> {
    let mut fields = Fields::new(value, "output")?;
    let kind = fields.need("type")?;
    let id = fields.string("id")?.filter(|id| !id.is_empty());
    let status = fields.string("status")?;
    fields.lost(
        &["agent"],
        "answers of several agents are not told apart",
        report,
    );
    fields.skip(&["created_by"]);
    let failed = matches!(status.as_deref(), Some("failed" | "incomplete"));
    let body = match kind.as_str() {
        "message" => {
            let mut content = Vec::new();
            // Empty parts stay, because stream events count them.
            for part in fields.list("content")? {
                content.push(decode_part(part, logprobs, report)?);
            }
            let mut message = message(content);
            message.phase = fields.string("phase")?;
            fields.skip(&["role"]);
            ItemBody::Message(message)
        }
        "reasoning" => ItemBody::Reasoning(Thought {
            summary: texts(fields.list("summary")?)?,
            text: texts(fields.list("content")?)?,
            encrypted: seal(Dialect::OpenAiResponses, fields.text("encrypted_content")?),
            ..thought()
        }),
        "function_call" | "custom_tool_call" => {
            let input = match kind == "custom_tool_call" {
                true => ToolInput::Text(fields.text("input")?),
                false => ToolInput::Arguments(fields.text("arguments")?.into()),
            };
            let tool = ToolName {
                namespace: fields.string("namespace")?,
                name: fields.need("name")?,
            };
            fields.lost(
                &["caller", "async"],
                "programmatic and asynchronous calls are not distinguished",
                report,
            );
            ItemBody::ToolCall(call(Some(fields.need("call_id")?), tool, input))
        }
        "web_search_call" => decode_search(&mut fields, id.clone())?,
        "file_search_call" => {
            let input = ToolInput::Search {
                queries: fields.strings("queries")?,
            };
            let mut found = Vec::new();
            for file in fields.list("results")? {
                let mut file = Fields::new(file, "file_search_call.results")?;
                found.push(part(Content::SearchResult {
                    title: file.text("filename")?,
                    source: file.text("file_id")?,
                    content: vec![text(file.text("text")?)],
                    encrypted: None,
                }));
            }
            let output = Some(ToolOutput::Parts(found));
            with_result(id.clone(), name("file_search"), input, output, failed)
        }
        "mcp_call" => {
            let tool = ToolName {
                namespace: Some(fields.need("server_label")?),
                name: fields.need("name")?,
            };
            let input = ToolInput::Arguments(fields.text("arguments")?.into());
            let failure = fields.take("error");
            let output = match (fields.string("output")?, &failure) {
                (_, Some(failure)) => ToolOutput::Error {
                    code: None,
                    message: hosted_tools::mcp_error_text(failure),
                },
                (output, None) => ToolOutput::Text(output.unwrap_or_default()),
            };
            fields.skip(&["approval_request_id"]);
            with_result(id.clone(), tool, input, Some(output), failure.is_some())
        }
        "code_interpreter_call" => decode_code(&mut fields, failed, report)?,
        "image_generation_call" => {
            let format = fields.string("output_format")?;
            let data = fields.string("result")?;
            fields.lost(
                &["error", "revised_prompt"],
                "details of the image generation",
                report,
            );
            fields.skip(&["action", "background", "quality", "size"]);
            let Some(data) = data.filter(|data| !data.is_empty()) else {
                report.loss("image_generation_call", "no image was generated");
                return Ok(None);
            };
            let mime = format!("image/{}", format.as_deref().unwrap_or("png"));
            let image = media::inline(Some(mime), &data, "image_generation_call.result")?;
            let image = Content::Media(Box::new(media::attachment(image)));
            ItemBody::Message(message(vec![part(image)]))
        }
        "compaction" => ItemBody::Compaction {
            summary: None,
            encrypted: seal(Dialect::OpenAiResponses, fields.need("encrypted_content")?),
        },
        "tool_search_call" if fields.string("execution")?.as_deref() == Some("client") => {
            let arguments = fields.take("arguments").unwrap_or_else(|| json!({}));
            builtin(fields.string("call_id")?, Builtin::ToolSearch, &arguments)
        }
        "tool_search_call" => {
            let arguments = fields.take("arguments").unwrap_or_else(|| json!({}));
            let input = ToolInput::Object(json_bytes(&arguments));
            let call_id = fields.string("call_id")?.or_else(|| id.clone());
            ItemBody::ToolCall(hosted(call_id, name(hosted_tools::SEARCH), input))
        }
        "tool_search_output" if fields.string("execution")?.as_deref() != Some("client") => {
            ItemBody::ToolResult(result(
                fields.string("call_id")?,
                name(hosted_tools::SEARCH),
                hosted_tools::found(&fields.list("tools")?),
            ))
        }
        "local_shell_call" => {
            let action = fields.take("action").unwrap_or_default();
            builtin(Some(fields.need("call_id")?), Builtin::LocalShell, &action)
        }
        "shell_call" => {
            let environment = fields.take("environment");
            let action = fields.take("action").unwrap_or_default();
            let mut shell = builtin(Some(fields.need("call_id")?), Builtin::Shell, &action);
            // In a container of the upstream the command has already run.
            if environment.is_some_and(|environment| environment["type"] != "local")
                && let ItemBody::ToolCall(call) = &mut shell
            {
                call.execution = Execution::Server;
            }
            shell
        }
        "apply_patch_call" => {
            let operation = fields.take("operation").unwrap_or_default();
            builtin(
                Some(fields.need("call_id")?),
                Builtin::ApplyPatch,
                &operation,
            )
        }
        "computer_call" => {
            fields.lost(
                &["pending_safety_checks"],
                "computer safety checks are not carried across protocols",
                report,
            );
            let mut actions = fields.list("actions")?;
            actions.extend(fields.take("action"));
            let input = ToolInput::Object(json_bytes(&json!({"actions": actions})));
            let call_id = Some(fields.need("call_id")?);
            ItemBody::ToolCall(call(call_id, name("computer"), input))
        }
        "shell_call_output" => {
            let output = Value::Array(fields.list("output")?);
            ItemBody::ToolResult(result(
                fields.string("call_id")?,
                name("shell"),
                ToolOutput::Json(json_bytes(&output)),
            ))
        }
        "current_time_reminder" | "reasoning_deadline" | "mcp_list_tools" => {
            report.ignored("output", "information for the model, not the client");
            return Ok(None);
        }
        "function_call_output"
        | "custom_tool_call_output"
        | "computer_call_output"
        | "local_shell_call_output"
        | "apply_patch_call_output"
        | "tool_search_output"
        | "additional_tools"
        | "configuration_update"
        | "program"
        | "program_output"
        | "mcp_approval_request"
        | "mcp_approval_response"
        | "multi_agent_call"
        | "multi_agent_call_output"
        | "agent_message"
        | "clock_call"
        | "clock_call_output"
        | "video_metadata_call"
        | "video_metadata_call_output"
        | "video_read_call"
        | "video_read_call_output" => {
            report.loss("output", "hosted tool activity without an equivalent");
            return Ok(None);
        }
        _ => {
            report.unknown(&format!("output.{kind}"));
            return Ok(None);
        }
    };
    fields.skip(&["caller", "max_output_length"]);
    fields.finish(report);
    Ok(Some(Item { id, status, body }))
}

/// Tools that the client runs under a type of their own.
fn builtin(call_id: Option<String>, tool: Builtin, input: &Value) -> ItemBody {
    let input = ToolInput::Builtin {
        tool,
        input: json_bytes(input),
    };
    ItemBody::ToolCall(call(call_id, name(tool.name()), input))
}

fn texts(parts: Vec<Value>) -> Result<Vec<String>> {
    let texts = parts
        .into_iter()
        .map(|part| Fields::new(part, "reasoning")?.text("text"));
    texts.collect()
}

fn decode_part(value: Value, logprobs: &mut Vec<Logprob>, report: &mut Report) -> Result<Part> {
    let mut fields = Fields::new(value, "output.content")?;
    let out = match fields.need("type")?.as_str() {
        "output_text" | "text" => {
            let mut out = text(fields.text("text")?);
            for annotation in fields.list("annotations")? {
                out.citations.extend(decode_annotation(annotation, report)?);
            }
            for token in fields.list("logprobs")? {
                logprobs.push(decode_logprob(token)?);
            }
            out
        }
        "refusal" => part(Content::Refusal(fields.text("refusal")?)),
        _ => return Err(error("output.content", "unknown content type")),
    };
    fields.finish(report);
    Ok(out)
}

fn decode_annotation(value: Value, report: &mut Report) -> Result<Option<Citation>> {
    let mut fields = Fields::new(value, "annotations")?;
    let kind = fields.need("type")?;
    let range = fields.count("start_index")?.zip(fields.count("end_index")?);
    let range = range.filter(|(start, end)| start < end);
    // File citations only mark an insertion point. The index of a path counts files.
    let index = fields.count("index")?.filter(|_| kind == "file_citation");
    let point = index.map(|index| (index, index));
    let target = range.or(point).map(|(start, end)| Span {
        start,
        end,
        unit: Unit::Character,
    });
    let source = match kind.as_str() {
        "url_citation" => CitationSource::Url {
            url: fields.need("url")?,
            title: fields.string("title")?,
        },
        "file_citation" | "container_file_citation" | "file_path" => CitationSource::File {
            id: fields.need("file_id")?,
            filename: fields.string("filename")?,
            container: fields.string("container_id")?,
            page: None,
        },
        _ => {
            report.loss("annotations", "unknown citation type");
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

/// A call and its result that the upstream reported together.
fn with_result(
    id: Option<String>,
    tool: ToolName,
    input: ToolInput,
    output: Option<ToolOutput>,
    failed: bool,
) -> ItemBody {
    let call = hosted(id, tool, input);
    let Some(output) = output else {
        return ItemBody::ToolCall(call);
    };
    let result = ToolResult {
        call_id: call.call_id.clone(),
        tool: Some(ToolName {
            namespace: call.tool.namespace.clone(),
            name: call.tool.name.clone(),
        }),
        is_error: failed.then_some(true),
        output,
        signature: None,
    };
    ItemBody::Message(message(vec![
        part(Content::ToolCall(call)),
        part(Content::ToolResult(result)),
    ]))
}

fn decode_search(fields: &mut Fields, id: Option<String>) -> Result<ItemBody> {
    let mut found = Vec::new();
    let mut add = |mut source: Fields| -> Result<()> {
        if let Some(url) = source.string("url")? {
            found.push(part(Content::SearchResult {
                title: source.text("title")?,
                source: url,
                content: Vec::new(),
                encrypted: None,
            }));
        }
        Ok(())
    };
    for source in fields.list("results")? {
        add(Fields::new(source, "web_search_call.results")?)?;
    }
    let mut queries = Vec::new();
    if let Some(mut action) = fields.object("action", "web_search_call.action")? {
        if let kind @ ("open_page" | "find_in_page") = action.text("type")?.as_str() {
            let mut input = json!({"url": action.string("url")?});
            if kind == "find_in_page" {
                input["pattern"] = action.text("pattern")?.into();
            }
            let input = ToolInput::Object(json_bytes(&input));
            return Ok(ItemBody::ToolCall(hosted(id, name("web_fetch"), input)));
        }
        queries = action.strings("queries")?;
        if queries.is_empty() {
            queries.extend(action.string("query")?);
        }
        for source in action.list("sources")? {
            add(Fields::new(source, "web_search_call.action.sources")?)?;
        }
    }
    let output = Some(ToolOutput::Parts(found));
    let input = ToolInput::Search { queries };
    Ok(with_result(id, name("web_search"), input, output, false))
}

fn decode_code(fields: &mut Fields, failed: bool, report: &mut Report) -> Result<ItemBody> {
    fields.skip(&["container_id"]);
    let code = fields.text("code")?;
    // Empty logs are an output too, unlike no logs at all.
    let mut logs: Option<String> = None;
    let mut images = Vec::new();
    for output in fields.list("outputs")? {
        let mut output = Fields::new(output, "code_interpreter_call.outputs")?;
        if let Some(text) = output.string("logs")? {
            logs.get_or_insert_default().push_str(&text);
        } else if let Some(url) = output.string("url")? {
            let mut image = media::url(url, "code_interpreter_call.outputs.url")?;
            image.content_type.get_or_insert("image/*".into());
            images.push(part(Content::Media(Box::new(media::attachment(image)))));
        } else {
            report.loss("code_interpreter_call.outputs", "unknown output type");
        }
    }
    let mut content = vec![part(Content::ExecutableCode {
        language: "python".into(),
        code,
    })];
    // An image also shows that the code ran.
    if logs.is_some() || !images.is_empty() {
        content.push(part(Content::CodeResult {
            outcome: if failed { "failed" } else { "ok" }.into(),
            output: logs.unwrap_or_default(),
        }));
    } else {
        report.loss(
            "code_interpreter_call.outputs",
            "code without a usable output has no result",
        );
    }
    content.append(&mut images);
    Ok(ItemBody::Message(message(content)))
}
