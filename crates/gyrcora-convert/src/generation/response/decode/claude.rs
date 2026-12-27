//! Claude content is one ordered list of blocks. Adjacent text blocks share a message.
use super::{
    Report, Result, error,
    fields::Fields,
    items::{
        self, Items, call, hosted, json_bytes, name, part, result, seal, text, thought, whole,
    },
    media, usage,
};
use crate::generation::hosted as hosted_tools;
use gyrcora_ir::generation::{
    Citation, CitationSource, Content, Finish, ItemBody, Output, Part, Span, Thought, ToolInput,
    ToolName, ToolOutput, ToolResult, Unit,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn decode(body: Value, report: &mut Report) -> Result<Output> {
    let mut body = Fields::new(body, "message")?;
    let mut out = Items::default();
    for block in body.list("content")? {
        decode_block(block, &mut out, report)?;
    }
    let sequence = body.string("stop_sequence")?;
    let finish = match body.need("stop_reason")?.as_str() {
        "end_turn" => Finish::EndTurn,
        "stop_sequence" => Finish::StopSequence(sequence),
        "max_tokens" => Finish::TokenLimit,
        "model_context_window_exceeded" => Finish::ContextLimit,
        "tool_use" => Finish::ToolCalls,
        "pause_turn" => Finish::PauseTurn,
        "compaction" => Finish::Compacted,
        "refusal" => Finish::Refusal,
        "schema_enforcement_failed" => Finish::SchemaFailed,
        other => Finish::Other(other.into()),
    };
    let usage = body.take("usage");
    let tier = usage.as_ref().and_then(|usage| usage.get("service_tier"));
    let output = Output {
        id: body.string("id")?,
        model: body.string("model")?,
        service_tier: items::decode_tier(tier.and_then(Value::as_str).map(str::to_owned)),
        usage: usage::decode(Dialect::Claude, usage, report)?,
        candidates: vec![items::candidate(0, out.finish(), finish)],
        ..Output::default()
    };
    body.lost(
        &[
            "stop_details",
            "container",
            "context_management",
            "input_transformations",
        ],
        "has no equivalent in other protocols",
        report,
    );
    body.ignored(
        &["diagnostics"],
        "explains the upstream's prompt cache",
        report,
    );
    body.skip(&["type", "role"]);
    body.finish(report);
    Ok(output)
}

fn decode_block(value: Value, out: &mut Items, report: &mut Report) -> Result<()> {
    let mut fields = Fields::new(value, "content")?;
    let kind = fields.need("type")?;
    match kind.as_str() {
        "text" => {
            let body = fields.text("text")?;
            let citations = decode_citations(&mut fields, &body, report)?;
            if !body.is_empty() || !citations.is_empty() {
                let mut part = text(body);
                part.citations = citations;
                out.part(part);
            }
        }
        // The text is empty when the request asked not to show it.
        "thinking" => out.body(ItemBody::Reasoning(Thought {
            text: Some(fields.text("thinking")?)
                .filter(|text| !text.is_empty())
                .into_iter()
                .collect(),
            encrypted: seal(Dialect::Claude, fields.text("signature")?),
            ..thought()
        })),
        "redacted_thinking" => out.body(ItemBody::Reasoning(Thought {
            redacted: seal(Dialect::Claude, fields.need("data")?),
            ..thought()
        })),
        "tool_use" => {
            fields.lost(
                &["toolset_name"],
                "toolset calls become ordinary calls",
                report,
            );
            let input = object(&mut fields)?;
            out.body(ItemBody::ToolCall(call(
                fields.string("id")?,
                name(fields.need("name")?),
                input,
            )));
        }
        "server_tool_use" => decode_hosted(&mut fields, out)?,
        "mcp_tool_use" => {
            let tool = ToolName {
                namespace: Some(fields.need("server_name")?),
                name: fields.need("name")?,
            };
            let input = object(&mut fields)?;
            out.body(ItemBody::ToolCall(hosted(
                fields.string("id")?,
                tool,
                input,
            )));
        }
        "mcp_tool_result" => {
            let output = match fields.take("content") {
                Some(Value::String(output)) => ToolOutput::Text(output),
                Some(Value::Array(blocks)) => ToolOutput::Parts(mcp_parts(blocks, report)?),
                _ => ToolOutput::Text(String::new()),
            };
            out.body(ItemBody::ToolResult(ToolResult {
                call_id: fields.string("tool_use_id")?,
                tool: None,
                is_error: fields.flag("is_error"),
                output,
                signature: None,
            }));
        }
        "code_execution_tool_result" | "bash_code_execution_tool_result" => {
            let id = fields.string("tool_use_id")?;
            out.code(id, part(decode_code_result(&mut fields, report)?));
        }
        "web_search_tool_result" => {
            let output = match fields.take("content") {
                Some(Value::Array(results)) => {
                    let mut parts = Vec::new();
                    for result in results {
                        let mut result = Fields::new(result, "web_search_result")?;
                        parts.push(part(Content::SearchResult {
                            title: result.text("title")?,
                            source: result.need("url")?,
                            content: Vec::new(),
                            encrypted: seal(Dialect::Claude, result.text("encrypted_content")?),
                        }));
                    }
                    ToolOutput::Parts(parts)
                }
                other => tool_error(other),
            };
            out.body(ItemBody::ToolResult(result(
                fields.string("tool_use_id")?,
                name("web_search"),
                output,
            )));
        }
        "web_fetch_tool_result" => {
            let output = match fields.take("content") {
                Some(content) if content.get("url").is_some() => {
                    ToolOutput::Parts(vec![decode_page(content, report)?])
                }
                other => tool_error(other),
            };
            out.body(ItemBody::ToolResult(result(
                fields.string("tool_use_id")?,
                name("web_fetch"),
                output,
            )));
        }
        "tool_search_tool_result" => {
            let content = fields.take("content").unwrap_or_default();
            out.body(ItemBody::ToolResult(result(
                fields.string("tool_use_id")?,
                name(hosted_tools::SEARCH),
                hosted_tools::decode_found(&content),
            )));
        }
        "compaction" => {
            fields.lost(
                &["signature", "tool_changes"],
                "compaction state belongs to Claude",
                report,
            );
            out.body(ItemBody::Compaction {
                summary: fields.string("content")?,
                encrypted: seal(Dialect::Claude, fields.text("encrypted_content")?),
            });
        }
        "advisor_tool_result"
        | "text_editor_code_execution_tool_result"
        | "mcp_tool_listing"
        | "container_upload" => {
            report.loss("content", "hosted tool output without an equivalent");
            return Ok(());
        }
        "fallback" => {
            report.ignored("content.fallback", "only records which model answered");
            return Ok(());
        }
        _ => {
            report.unknown(&format!("content.{kind}"));
            return Ok(());
        }
    }
    fields.ignored(
        &["caller"],
        "programmatic calls are not distinguished",
        report,
    );
    fields.finish(report);
    Ok(())
}

fn object(fields: &mut Fields) -> Result<ToolInput> {
    match fields.take("input").unwrap_or_else(|| json!({})) {
        input @ Value::Object(_) => Ok(ToolInput::Object(json_bytes(&input))),
        _ => Err(error("content.input", "expected an object")),
    }
}

fn decode_hosted(fields: &mut Fields, out: &mut Items) -> Result<()> {
    let tool = fields.need("name")?;
    let id = fields.string("id")?;
    let input = fields.take("input").unwrap_or_else(|| json!({}));
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
    let code = match tool.as_str() {
        "code_execution" => text("code").map(|code| ("python", code)),
        "bash_code_execution" => text("command").map(|code| ("bash", code)),
        _ => None,
    };
    if let Some((language, code)) = code {
        let code = Content::ExecutableCode {
            language: language.into(),
            code,
        };
        out.code(id, part(code));
        return Ok(());
    }
    if tool.starts_with("tool_search_tool_") {
        let input = ToolInput::Object(json_bytes(&input));
        out.body(ItemBody::ToolCall(hosted(
            id,
            name(hosted_tools::SEARCH),
            input,
        )));
        return Ok(());
    }
    let input = match text("query") {
        Some(query) => ToolInput::Search {
            queries: vec![query],
        },
        None => ToolInput::Object(json_bytes(&input)),
    };
    out.body(ItemBody::ToolCall(hosted(id, name(tool), input)));
    Ok(())
}

fn decode_code_result(fields: &mut Fields, report: &mut Report) -> Result<Content> {
    let Some(mut content) = fields.object("content", "content.code_execution")? else {
        return Err(error("content.code_execution", "required field is missing"));
    };
    if let Some(code) = content.string("error_code")? {
        return Ok(Content::CodeResult {
            outcome: match code.as_str() {
                "execution_time_exceeded" => "deadline_exceeded",
                _ => "failed",
            }
            .into(),
            output: code,
        });
    }
    content.lost(
        &["content", "encrypted_stdout"],
        "files and encrypted output stay with the upstream",
        report,
    );
    let ok = content
        .take("return_code")
        .and_then(|code| code.as_i64())
        .unwrap_or_default()
        == 0;
    Ok(Content::CodeResult {
        outcome: if ok { "ok" } else { "failed" }.into(),
        output: content.text("stdout")? + &content.text("stderr")?,
    })
}

fn tool_error(content: Option<Value>) -> ToolOutput {
    let code = content
        .as_ref()
        .and_then(|content| content.get("error_code")?.as_str())
        .map(str::to_owned);
    ToolOutput::Error {
        message: code
            .clone()
            .unwrap_or_else(|| "the hosted tool failed".into()),
        code,
    }
}

fn decode_page(content: Value, report: &mut Report) -> Result<Part> {
    let mut page = Fields::new(content, "web_fetch_result")?;
    let source = page.need("url")?;
    let mut title = String::new();
    let mut content = Vec::new();
    if let Some(mut document) = page.object("content", "web_fetch_result.content")? {
        title = document.text("title")?;
        if let Some(mut body) = document.object("source", "web_fetch_result.content.source")? {
            match body.string("type")?.as_deref() {
                Some("text") => content.push(text(body.text("data")?)),
                _ => report.loss("web_fetch_result", "fetched PDF documents are left out"),
            }
        }
    }
    Ok(part(Content::SearchResult {
        title,
        source,
        content,
        encrypted: None,
    }))
}

fn mcp_parts(blocks: Vec<Value>, report: &mut Report) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    for block in blocks {
        let mut block = Fields::new(block, "mcp_tool_result.content")?;
        match block.string("type")?.as_deref() {
            Some("text") => parts.push(text(block.text("text")?)),
            Some("image") => {
                if let Some(mut source) = block.object("source", "mcp_tool_result.source")? {
                    let mime = source.string("media_type")?;
                    let data = source.need("data")?;
                    let image = media::inline(mime, &data, "mcp_tool_result.source.data")?;
                    parts.push(part(Content::Media(Box::new(media::attachment(image)))));
                }
            }
            _ => report.loss("mcp_tool_result", "unknown content type"),
        }
    }
    Ok(parts)
}

/// Claude cites for a whole text block and gives no position within it.
fn decode_citations(fields: &mut Fields, text: &str, report: &mut Report) -> Result<Vec<Citation>> {
    let mut out = Vec::new();
    for value in fields.list("citations")? {
        let mut fields = Fields::new(value, "content.citations")?;
        let kind = fields.need("type")?;
        let quoted_text = fields.string("cited_text")?.filter(|text| !text.is_empty());
        let mut replay = None;
        let mut span = |start: &str, end: &str, unit: Unit| -> Result<Span> {
            Ok(Span {
                start: fields.count(start)?.unwrap_or_default(),
                end: fields.count(end)?.unwrap_or_default(),
                unit,
            })
        };
        let source = match kind.as_str() {
            "web_search_result_location" => {
                replay = seal(Dialect::Claude, fields.text("encrypted_index")?);
                CitationSource::Url {
                    url: fields.need("url")?,
                    title: fields.string("title")?,
                }
            }
            "search_result_location" => {
                let span = span("start_block_index", "end_block_index", Unit::Block)?;
                CitationSource::SearchResult {
                    index: fields.index("search_result_index")?.unwrap_or_default(),
                    source: fields.need("source")?,
                    title: fields.string("title")?,
                    span: Some(span),
                }
            }
            "char_location" | "page_location" | "content_block_location" => {
                let span = match kind.as_str() {
                    "char_location" => span("start_char_index", "end_char_index", Unit::Character),
                    "page_location" => span("start_page_number", "end_page_number", Unit::Page),
                    _ => span("start_block_index", "end_block_index", Unit::Block),
                }?;
                CitationSource::Document {
                    index: fields.index("document_index")?.unwrap_or_default(),
                    title: fields.string("document_title")?,
                    file_id: fields.string("file_id")?,
                    span,
                }
            }
            _ => {
                report.loss("content.citations", "unknown citation type");
                continue;
            }
        };
        fields.finish(report);
        out.push(Citation {
            target: whole(text),
            source,
            quoted_text,
            replay,
        });
    }
    Ok(out)
}
