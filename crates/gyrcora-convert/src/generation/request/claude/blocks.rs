//! Message content blocks in both directions.
use super::tools::decode as decode_tools;
use crate::generation::{
    Report, error, hosted,
    request::{
        Result, base64,
        controls::{
            claude_cache, decode_claude_cache, json_bytes, lose, part, seal, set_effort, text,
        },
        fields::{Fields, Path},
        history::{Turn, mark_output},
        media::{self, Form, Kind},
        tools::{by_name, tool as declaration, tool_name},
    },
    response::items::whole,
};
use gyrcora_ir::{
    generation::{
        Citation, CitationSource, ConfigurationUpdate, Content, Execution, Field, Item, ItemBody,
        Part, Reasoning, Role, Sealed, Span, Thought, ToolCall, ToolClass, ToolInput, ToolKind,
        ToolName, ToolOutput, ToolResult, ToolSelector, Unit,
    },
    media::{Media, Source},
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

/// The tool that a change refers to. MCP tools are only known through their server.
fn selected(tool: &Value, at: &Path<'_>) -> Result<ToolSelector> {
    if let Some(server) = tool["server_name"].as_str() {
        return Ok(ToolSelector {
            class: Some(ToolClass::Builtin),
            tool: tool_name(server.to_owned()),
        });
    }
    let name = tool["name"].as_str();
    let name = name.ok_or_else(|| at.error("expected a tool reference"))?;
    Ok(by_name(name.to_owned()))
}

fn one_of_server(tool: &Value) -> bool {
    tool["server_name"].is_string() && tool["name"].is_string()
}

/// `answered` is true when a later user message exists.
pub(super) fn decode_message(
    value: Value,
    answered: bool,
    at: &Path<'_>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::new(value, at)?;
    let role: String = fields.required("role")?;
    let role: fn() -> Role = match role.as_str() {
        "user" => || Role::User,
        "assistant" => || Role::Assistant,
        "system" => || Role::System,
        _ => return Err(at.key("role").error("unknown message role")),
    };
    // Such a message no longer has text once the next user message arrives.
    let cleared =
        fields.get::<String>("clear_at")?.as_deref() == Some("next_user_message") && answered;
    let content = fields.take("content");
    let config = fields.take("output_config");
    fields.finish(report);

    let mut turn = Turn::new(items, role, None);
    if let Some(config) = config {
        let at = at.key("output_config");
        let mut config = Fields::new(config, &at)?;
        let mut reasoning = Reasoning::default();
        set_effort(&mut reasoning, config.take("effort"), &at.key("effort"))?;
        config.finish(report);
        turn.item(ItemBody::Configuration(Box::new(ConfigurationUpdate {
            agent: None,
            reasoning: Field::Value(reasoning),
            output: Field::Absent,
            tools: Field::Absent,
        })));
    }
    let at = at.key("content");
    match content {
        None => {}
        Some(Value::String(_)) if cleared => {}
        Some(Value::String(content)) => turn.part(text(content)),
        Some(Value::Array(blocks)) => {
            for (index, block) in blocks.into_iter().enumerate() {
                if cleared && block.get("type").is_some_and(|kind| kind == "text") {
                    continue;
                }
                decode_block(block, &at.index(index), &mut turn, report)?;
            }
        }
        Some(_) => return Err(at.error("expected text or content blocks")),
    }
    turn.close();
    Ok(())
}

fn decode_block(
    value: Value,
    at: &Path<'_>,
    turn: &mut Turn<'_>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    match kind.as_str() {
        "text" | "image" | "document" | "search_result" => {
            for part in decode_content(&kind, &mut fields, report)? {
                turn.part(part);
            }
        }
        "thinking" => {
            let signature: Option<String> = fields.get("signature")?;
            turn.item(ItemBody::Reasoning(Thought {
                text: vec![fields.required("thinking")?],
                summary: Vec::new(),
                encrypted: signature
                    .filter(|signature| !signature.is_empty())
                    .map(|signature| seal(Dialect::Claude, signature)),
                redacted: None,
            }));
        }
        "redacted_thinking" => turn.item(ItemBody::Reasoning(Thought {
            text: Vec::new(),
            summary: Vec::new(),
            encrypted: None,
            redacted: Some(seal(Dialect::Claude, fields.required("data")?)),
        })),
        "tool_use" => {
            fields.lost(
                &["messages.tool_use.toolset_name", "messages.tool_use.caller"],
                "toolset and programmatic calls become ordinary calls",
                report,
            );
            fields.ignored(
                &["messages.tool_use.cache_control"],
                "only affects cost",
                report,
            );
            let input = fields.take("input").unwrap_or_else(|| json!({}));
            if !input.is_object() {
                return Err(at.key("input").error("expected an object"));
            }
            turn.item(ItemBody::ToolCall(ToolCall {
                call_id: fields.get("id")?,
                tool: tool_name(fields.required("name")?),
                execution: Execution::Client,
                input: ToolInput::Object(json_bytes(&input)),
                signature: None,
            }));
        }
        "tool_result" => {
            let result = decode_result(&mut fields, report)?;
            turn.item(ItemBody::ToolResult(result));
        }
        "server_tool_use" => decode_server_use(&mut fields, turn)?,
        "code_execution_tool_result" | "bash_code_execution_tool_result" => {
            fields.take("tool_use_id");
            let content = fields.take("content").unwrap_or_default();
            let text = |key: &str| content.get(key).and_then(Value::as_str).unwrap_or_default();
            let ok = content.get("return_code").and_then(Value::as_i64) == Some(0);
            turn.part(part(Content::CodeResult {
                outcome: if ok { "ok" } else { "failed" }.into(),
                output: format!("{}{}", text("stdout"), text("stderr")),
            }));
        }
        "web_search_tool_result" => {
            let mut parts = Vec::new();
            let content = fields.take("content").unwrap_or_default();
            let error = content["error_code"].as_str().map(str::to_owned);
            if let Value::Array(results) = content {
                for result in results {
                    let text = |key: &str| {
                        let text = result.get(key).and_then(Value::as_str);
                        text.unwrap_or_default().to_owned()
                    };
                    parts.push(part(Content::SearchResult {
                        title: text("title"),
                        source: text("url"),
                        content: Vec::new(),
                        encrypted: credential(text("encrypted_content")),
                    }));
                }
            }
            turn.item(ItemBody::ToolResult(ToolResult {
                call_id: fields.get("tool_use_id")?,
                tool: Some(tool_name("web_search".into())),
                is_error: None,
                output: match error {
                    Some(code) => ToolOutput::Error {
                        message: "the search failed".into(),
                        code: Some(code),
                    },
                    None => ToolOutput::Parts(parts),
                },
                signature: None,
            }));
        }
        "web_fetch_tool_result" | "tool_search_tool_result" | "mcp_tool_result" => {
            let content = fields.take("content").unwrap_or_default();
            let error = |content: &Value| ToolOutput::Error {
                code: content["error_code"].as_str().map(str::to_owned),
                message: "the page could not be read".into(),
            };
            let output = match (kind.as_str(), content) {
                ("tool_search_tool_result", content) => hosted::decode_found(&content),
                ("web_fetch_tool_result", content) if content["url"].is_null() => error(&content),
                // Only the address can be replayed, and that is in the call.
                ("web_fetch_tool_result", _) => ToolOutput::Parts(Vec::new()),
                (_, Value::Array(blocks)) => {
                    ToolOutput::Parts(decode_parts(blocks, &at.key("content"), report)?)
                }
                (_, content) => ToolOutput::Text(content.as_str().unwrap_or_default().into()),
            };
            turn.item(ItemBody::ToolResult(ToolResult {
                call_id: fields.get("tool_use_id")?,
                tool: None,
                is_error: fields.get("is_error")?,
                output,
                signature: None,
            }));
        }
        "mcp_tool_use" => {
            let input = fields.take("input").unwrap_or_else(|| json!({}));
            turn.item(ItemBody::ToolCall(ToolCall {
                call_id: fields.get("id")?,
                tool: ToolName {
                    namespace: Some(fields.required("server_name")?),
                    name: fields.required("name")?,
                },
                execution: Execution::Server,
                input: ToolInput::Object(json_bytes(&input)),
                signature: None,
            }));
            fields.take("caller");
        }
        "mcp_tool_listing" => {
            report.ignored(
                "messages.mcp_tool_listing",
                "the target lists the tools of a server itself",
            );
            return Ok(());
        }
        "compaction" => {
            fields.lost(
                &[
                    "messages.compaction.signature",
                    "messages.compaction.tool_changes",
                ],
                "compaction state belongs to Claude",
                report,
            );
            let encrypted: Option<String> = fields.get("encrypted_content")?;
            turn.item(ItemBody::Compaction {
                summary: fields.get("content")?,
                encrypted: encrypted.map(|data| seal(Dialect::Claude, data)),
            });
        }
        "mid_conv_system" => {
            let at = at.key("content");
            for (index, block) in fields.array("content")?.into_iter().enumerate() {
                decode_block(block, &at.index(index), turn, report)?;
            }
        }
        "tool_addition" => {
            let mut tool: Value = fields.required("tool")?;
            match tool.get_mut("definition").map(Value::take) {
                Some(definition) => {
                    let tools = decode_tools(vec![definition], &at.key("tool"), report)?;
                    turn.item(ItemBody::AddTools(tools));
                }
                // The other tools of the server must not open with it.
                None if one_of_server(&tool) => report.loss(
                    "messages.tool_addition",
                    "a single MCP tool cannot be added to its server",
                ),
                None => {
                    let kind = ToolKind::Reference(selected(&tool, &at.key("tool"))?);
                    let known = declaration("", kind, Execution::Unspecified);
                    turn.item(ItemBody::AddTools(vec![known]));
                }
            }
        }
        "tool_removal" => {
            let tool: Value = fields.required("tool")?;
            let selector = selected(&tool, &at.key("tool"))?;
            lose(
                one_of_server(&tool),
                "messages.tool_removal",
                "removing one MCP tool removes its whole server",
                report,
            );
            turn.item(ItemBody::RemoveTools(vec![selector]));
        }
        "advisor_tool_result" | "text_editor_code_execution_tool_result" => {
            report.loss(
                "messages",
                "hosted tool history cannot be replayed elsewhere",
            );
            return Ok(());
        }
        "container_upload" => {
            report.loss(
                "messages.container_upload",
                "containers belong to the upstream that made them",
            );
            return Ok(());
        }
        "fallback" => {
            report.ignored("messages.fallback", "only records which model answered");
            return Ok(());
        }
        _ => return Err(at.key("type").error("unknown content block")),
    }
    // Reasoning and hosted blocks cannot carry the mark to another protocol.
    fields.ignored(&["messages.cache_control"], "only affects cost", report);
    fields.finish(report);
    Ok(())
}

fn decode_server_use(fields: &mut Fields<'_>, turn: &mut Turn<'_>) -> Result<()> {
    fields.take("caller");
    let name: String = fields.required("name")?;
    let id = fields.get("id")?;
    let input = fields.take("input").unwrap_or_default();
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
    let code = match name.as_str() {
        "code_execution" => text("code").map(|code| ("python", code)),
        "bash_code_execution" => text("command").map(|code| ("bash", code)),
        _ => None,
    };
    if let Some((language, code)) = code {
        turn.part(part(Content::ExecutableCode {
            language: language.into(),
            code,
        }));
        return Ok(());
    }
    let (name, query) = match name.starts_with("tool_search_tool_") {
        true => (hosted::SEARCH.to_owned(), None),
        false => (name, text("query")),
    };
    let input = match query {
        Some(query) => ToolInput::Search {
            queries: vec![query],
        },
        None => ToolInput::Object(json_bytes(&input)),
    };
    turn.item(ItemBody::ToolCall(ToolCall {
        call_id: id,
        tool: tool_name(name),
        execution: Execution::Server,
        input,
        signature: None,
    }));
    Ok(())
}

fn decode_result(fields: &mut Fields<'_>, report: &mut Report) -> Result<ToolResult> {
    fields.lost(
        &["messages.tool_result.toolset_name"],
        "toolset results become ordinary results",
        report,
    );
    let mut is_error = fields.get("is_error")?;
    match fields.get::<String>("status")?.as_deref() {
        None | Some("completed") => {}
        Some("failed") => is_error = Some(true),
        // Sending it on would turn a placeholder into the call's final result.
        Some("running") => {
            return Err(fields
                .at
                .key("status")
                .error("target cannot keep a tool call open for a later result"));
        }
        Some(_) => return Err(fields.at.key("status").error("unknown tool result status")),
    }
    let at = fields.at.key("content");
    let output = match fields.take("content") {
        None => ToolOutput::Text(String::new()),
        Some(Value::String(output)) => ToolOutput::Text(output),
        Some(Value::Array(blocks)) => ToolOutput::Parts(decode_parts(blocks, &at, report)?),
        Some(_) => return Err(at.error("expected text or content blocks")),
    };
    Ok(ToolResult {
        call_id: Some(fields.required("tool_use_id")?),
        tool: None,
        is_error,
        output: mark_output(output, decode_claude_cache(fields, report)?),
        signature: None,
    })
}

/// Blocks where only content is allowed: system prompts, results and documents.
pub(super) fn decode_parts(
    blocks: Vec<Value>,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<Part>> {
    let mut out = Vec::with_capacity(blocks.len());
    for (index, block) in blocks.into_iter().enumerate() {
        let at = at.index(index);
        let mut fields = Fields::new(block, &at)?;
        let kind: String = fields.required("type")?;
        out.extend(decode_content(&kind, &mut fields, report)?);
        fields.finish(report);
    }
    Ok(out)
}

fn decode_content(kind: &str, fields: &mut Fields<'_>, report: &mut Report) -> Result<Vec<Part>> {
    let at = fields.at;
    let mut parts = match kind {
        "text" => {
            let text: String = fields.required("text")?;
            let mut citations = Vec::new();
            let parent = at.key("citations");
            for (index, citation) in fields.array("citations")?.into_iter().enumerate() {
                let decoded = decode_citation(citation, &parent.index(index), report)?;
                citations.extend(decoded.map(|citation| Citation {
                    target: whole(&text),
                    ..citation
                }));
            }
            let mut out = part(Content::Text(text));
            out.citations = citations;
            vec![out]
        }
        "image" => {
            fields.lost(
                &["messages.image.transformations"],
                "target applies its own handling to large images",
                report,
            );
            let at = at.key("source");
            let mut source = Fields::new(fields.required("source")?, &at)?;
            let media = decode_source(&mut source, media::ANY_IMAGE)?;
            source.finish(report);
            vec![part(Content::Media(Box::new(media::attachment(media))))]
        }
        "document" => decode_document(fields, report)?,
        "search_result" => {
            fields.ignored(
                &["messages.search_result.citations"],
                "target cites on its own terms",
                report,
            );
            let content = fields.array("content")?;
            vec![part(Content::SearchResult {
                title: fields.required("title")?,
                source: fields.required("source")?,
                content: decode_parts(content, &at.key("content"), report)?,
                encrypted: None,
            })]
        }
        "tool_reference" => vec![part(Content::ToolReference(fields.required("tool_name")?))],
        "browser_state" => {
            fields.lost(
                &[
                    "messages.browser_state.tabs",
                    "messages.browser_state.state_changes",
                ],
                "target has no browser state",
                report,
            );
            Vec::new()
        }
        _ => return Err(at.key("type").error("content block is not allowed here")),
    };
    let cache = decode_claude_cache(fields, report)?;
    if let Some(last) = parts.last_mut() {
        last.cache_control = cache;
    }
    Ok(parts)
}

fn decode_source(source: &mut Fields<'_>, any: &str) -> Result<Media> {
    let kind: String = source.required("type")?;
    let mime: Option<String> = source.get("media_type")?;
    match kind.as_str() {
        "base64" => {
            let data: String = source.required("data")?;
            media::from_base64(mime, &data, source.at)
        }
        "text" => Ok(Media {
            content_type: Some("text/plain".into()),
            source: Source::Inline(source.required::<String>("data")?.into()),
        }),
        "url" => media::from_url(source.required("url")?, Some(any), source.at),
        "file" => Ok(media::file_id(source.required("file_id")?, Some(any))),
        _ => Err(source.at.key("type").error("unknown media source")),
    }
}

fn decode_document(fields: &mut Fields<'_>, report: &mut Report) -> Result<Vec<Part>> {
    let title: Option<String> = fields.get("title")?;
    fields.lost(
        &["messages.document.context"],
        "target has no document context",
        report,
    );
    fields.lost(
        &["messages.document.citations"],
        "target cannot be asked to cite documents",
        report,
    );
    let at = fields.at.key("source");
    let mut source = Fields::new(fields.required("source")?, &at)?;
    // A document can also be a list of blocks, which reads the same without the wrapper.
    if source.has("content") {
        source.take("type");
        lose(
            title.is_some(),
            "messages.document.title",
            "inline document converted to its content",
            report,
        );
        let content: Value = source.required("content")?;
        source.finish(report);
        return match content {
            Value::String(content) => Ok(vec![text(content)]),
            Value::Array(blocks) => decode_parts(blocks, &at.key("content"), report),
            _ => Err(at.key("content").error("expected text or content blocks")),
        };
    }
    let mut document = media::attachment(decode_source(&mut source, "application/pdf")?);
    source.finish(report);
    document.title = title;
    Ok(vec![part(Content::Media(Box::new(document)))])
}

fn credential(value: String) -> Option<Sealed> {
    (!value.is_empty()).then(|| seal(Dialect::Claude, value))
}

fn decode_citation(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<Citation>> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let quoted_text = fields.get("cited_text")?;
    let mut replay = None;
    let mut span = |start: &str, end: &str, unit: Unit| -> Result<Span> {
        Ok(Span {
            start: fields.required(start)?,
            end: fields.required(end)?,
            unit,
        })
    };
    let source = match kind.as_str() {
        "web_search_result_location" => {
            let encrypted: Option<String> = fields.get("encrypted_index")?;
            replay = credential(encrypted.unwrap_or_default());
            CitationSource::Url {
                url: fields.required("url")?,
                title: fields.get("title")?,
            }
        }
        "search_result_location" => {
            let span = span("start_block_index", "end_block_index", Unit::Block)?;
            CitationSource::SearchResult {
                index: fields.required("search_result_index")?,
                source: fields.required("source")?,
                title: fields.get("title")?,
                span: Some(span),
            }
        }
        "char_location" | "page_location" | "content_block_location" => {
            let span = match kind.as_str() {
                "char_location" => span("start_char_index", "end_char_index", Unit::Character)?,
                "page_location" => span("start_page_number", "end_page_number", Unit::Page)?,
                _ => span("start_block_index", "end_block_index", Unit::Block)?,
            };
            CitationSource::Document {
                index: fields.required("document_index")?,
                title: fields.get("document_title")?,
                file_id: fields.get("file_id")?,
                span,
            }
        }
        _ => {
            report.loss("messages.text.citations", "unknown citation type");
            return Ok(None);
        }
    };
    fields.finish(report);
    Ok(Some(Citation {
        target: None,
        source,
        quoted_text,
        replay,
    }))
}

/// Encodes content for messages, the system prompt and tool results. Claude rejects
/// blank text blocks, so they are left out.
pub(super) fn encode_parts(parts: Vec<Part>, report: &mut Report) -> Result<Vec<Value>> {
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let mut block = match part.body {
            Content::Text(text) if text.trim().is_empty() => continue,
            Content::Text(text) => json!({ "type": "text", "text": text }),
            Content::Media(attachment) => {
                let attachment = *attachment;
                lose(
                    attachment.video.is_some()
                        || attachment.resolution.is_some()
                        || attachment.detail.is_some_and(|detail| detail != "auto"),
                    "items.media.processing",
                    "target has no media processing options",
                    report,
                );
                let kind = media::kind(&attachment.media);
                let form = media::form(attachment.media, "items.media")?;
                encode_media(kind, form, attachment.title.or(attachment.filename))?
            }
            Content::SearchResult {
                title,
                source,
                content,
                encrypted: _,
            } => json!({
                "type": "search_result",
                "title": title,
                "source": source,
                "content": encode_parts(content, report)?
            }),
            Content::ToolReference(name) => json!({ "type": "tool_reference", "tool_name": name }),
            _ => {
                return Err(error(
                    "items.content",
                    "target has no block for this content",
                ));
            }
        };
        if let Some(cache) = &part.cache_control {
            block["cache_control"] = claude_cache(cache);
        }
        out.push(block);
    }
    Ok(out)
}

fn encode_media(kind: Kind, form: Form, title: Option<String>) -> Result<Value> {
    let block = match kind {
        Kind::Image => "image",
        Kind::Document => "document",
        Kind::Audio | Kind::Video => {
            return Err(error("items.media", "target reads neither audio nor video"));
        }
    };
    let source = match form {
        Form::Inline { mime, data } => {
            let mime = media::essence(&mime);
            match (kind, mime) {
                (Kind::Image, "image/jpeg" | "image/png" | "image/gif" | "image/webp")
                | (Kind::Document, "application/pdf") => {
                    json!({ "type": "base64", "media_type": mime, "data": base64::encode(&data) })
                }
                (Kind::Image, "image/jpg") => {
                    json!({ "type": "base64", "media_type": "image/jpeg", "data": base64::encode(&data) })
                }
                (Kind::Document, _) => match std::str::from_utf8(&data) {
                    Ok(text) => {
                        json!({ "type": "text", "media_type": "text/plain", "data": text })
                    }
                    Err(_) => {
                        return Err(error(
                            "items.media",
                            "target reads only PDF and text documents",
                        ));
                    }
                },
                _ => {
                    return Err(error(
                        "items.media",
                        "target reads only JPEG, PNG, GIF and WebP images",
                    ));
                }
            }
        }
        Form::Uri { uri, .. } => json!({ "type": "url", "url": uri }),
        Form::File { id, .. } => json!({ "type": "file", "file_id": id }),
    };
    let mut out = json!({ "type": block, "source": source });
    if kind == Kind::Document
        && let Some(title) = title
    {
        out["title"] = title.into();
    }
    Ok(out)
}
