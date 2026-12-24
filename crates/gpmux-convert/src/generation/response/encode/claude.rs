//! Claude content is one ordered list of blocks.
use super::{
    Options, Report, Result, error, id,
    items::{
        self, abnormal, arguments_object, cited, finish_of, flat_name, for_client, output_text,
        take_result, unseal, visible, whole,
    },
    single, transcript, usage,
};
use gpmux_ir::generation::{
    Citation, CitationSource, Content, Finish, Item, ItemBody, Output, Part, Span, Thought,
    ToolCall, ToolInput, ToolOutput, ToolResult, Unit, Usage,
};
use gpmux_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn encode(
    mut output: Output,
    options: &Options,
    report: &mut Report,
) -> Result<Value> {
    let mut candidate =
        single(&mut output)?.ok_or_else(|| error("candidates", "the upstream sent no answer"))?;
    let finish = finish_of(&mut candidate)?;
    let mut sequence = None;
    let reason = match finish {
        Finish::EndTurn => "end_turn",
        Finish::StopSequence(matched) => {
            sequence = matched;
            "stop_sequence"
        }
        Finish::TokenLimit => "max_tokens",
        Finish::ContextLimit => "model_context_window_exceeded",
        Finish::ToolCalls => "tool_use",
        Finish::PauseTurn => "pause_turn",
        Finish::Compacted => "compaction",
        Finish::SchemaFailed => "schema_enforcement_failed",
        Finish::Refusal => "refusal",
        Finish::Safety => {
            report.loss("finish", "a content filter reads as a refusal of the model");
            "refusal"
        }
        Finish::InvalidToolCall | Finish::Other(_) => return Err(abnormal(&finish)),
    };
    if !candidate.logprobs.is_empty() {
        report.loss("logprobs", "Claude does not report probabilities");
    }
    if !candidate.grounding.is_empty() {
        report.loss("citations", "sources without any text to cite them");
    }

    let mut content = Vec::new();
    let mut items: Vec<_> = candidate.items.into_iter().map(Some).collect();
    for at in 0..items.len() {
        let Some(item) = items[at].take() else {
            continue;
        };
        encode_item(item, &mut items, &mut content, report)?;
    }

    let counts = match output.usage {
        Some(usage) => usage,
        None => {
            if !options.stream {
                report.loss("usage", "counts the upstream did not report are zero");
            }
            Usage {
                input: Some(0),
                output: Some(0),
                ..Usage::default()
            }
        }
    };
    let mut counts = usage::encode(Dialect::Claude, counts, report)?;
    if let Some(tier) = items::encode_tier(
        output.service_tier,
        &["standard", "priority", "batch"],
        report,
    ) {
        counts["service_tier"] = tier.into();
    }
    Ok(json!({
        "id": options.response_id, "type": "message", "role": "assistant",
        "model": options.model, "content": content, "stop_reason": reason,
        "stop_sequence": sequence, "usage": counts,
    }))
}

fn encode_item(
    item: Item,
    rest: &mut [Option<Item>],
    out: &mut Vec<Value>,
    report: &mut Report,
) -> Result<()> {
    match item.body {
        ItemBody::Reasoning(thought) => out.extend(encode_thought(thought, report)),
        ItemBody::ToolCall(call) if for_client(&call) => {
            if call.signature.is_some() {
                report.loss("signature", "Claude does not sign tool calls");
            }
            let id = call.call_id.unwrap_or_else(|| id("toolu_"));
            let input = arguments_object(call.input)?;
            out.push(json!({
                "type": "tool_use", "id": identifier("toolu_", id),
                "name": flat_name(call.tool), "input": input,
            }));
        }
        ItemBody::ToolCall(call) => {
            // A hosted call without its result makes the message invalid as history.
            let result = take_result(rest, call.call_id.as_ref());
            match result {
                Some(result) => encode_hosted(call, result, out, report)?,
                None => report.loss("tools.hosted", "a hosted tool call without its result"),
            }
        }
        ItemBody::ToolResult(_) => {
            report.loss("tools.hosted", "a hosted tool result without its call");
        }
        ItemBody::Message(message) => encode_parts(message.content, out, report),
        ItemBody::Compaction { summary, encrypted } => {
            let sealed = unseal(&encrypted, Dialect::Claude);
            if summary.is_none() && sealed.is_none() {
                report.loss("compaction", "compacted history of another protocol");
                return Ok(());
            }
            let mut block = json!({"type": "compaction", "content": summary});
            if let Some(sealed) = sealed {
                block["encrypted_content"] = sealed.into();
            }
            out.push(block);
        }
        _ => report.loss("output", "an item without an equivalent"),
    }
    Ok(())
}

/// A credential of another protocol is dropped. Only the readable text is shown.
fn encode_thought(thought: Thought, report: &mut Report) -> Option<Value> {
    if let Some(data) = unseal(&thought.redacted, Dialect::Claude) {
        return Some(json!({"type": "redacted_thinking", "data": data}));
    }
    let signature = unseal(&thought.encrypted, Dialect::Claude);
    if signature.is_none() && thought.encrypted.is_some() {
        report.loss(
            "reasoning.encrypted",
            "the credential belongs to another protocol",
        );
    }
    let text = visible(&thought, report);
    if text.is_empty() && signature.is_none() {
        return None;
    }
    Some(json!({
        "type": "thinking", "thinking": text, "signature": signature.unwrap_or_default(),
    }))
}

fn encode_parts(parts: Vec<Part>, out: &mut Vec<Value>, report: &mut Report) {
    let mut parts = parts.into_iter().peekable();
    while let Some(part) = parts.next() {
        if part.signature.is_some() {
            report.loss("signature", "Claude does not sign text");
        }
        match part.body {
            // Claude rejects empty text in later requests.
            Content::Text(text) if text.is_empty() => {
                if !part.citations.is_empty() {
                    report.loss("citations", "sources without any text to cite them");
                }
            }
            Content::Text(text) => {
                let citations = encode_citations(part.citations, &text, report);
                let mut block = json!({"type": "text", "text": text});
                if !citations.is_empty() {
                    block["citations"] = citations.into();
                }
                out.push(block);
            }
            Content::Refusal(text) => {
                report.loss("refusal", "the refusal reads as ordinary text");
                if !text.is_empty() {
                    out.push(json!({"type": "text", "text": text}));
                }
            }
            Content::Media(attachment) => {
                if let Some(text) = transcript(*attachment, report) {
                    out.push(json!({"type": "text", "text": text}));
                }
            }
            Content::ExecutableCode { language, code } => {
                let next = parts.next_if(|next| matches!(next.body, Content::CodeResult { .. }));
                match next.map(|next| next.body) {
                    Some(Content::CodeResult { outcome, output }) => {
                        out.extend(encode_code(&language, code, &outcome, output));
                    }
                    _ => report.loss("code", "hosted code without its result"),
                }
            }
            Content::CodeResult { .. } => report.loss("code", "a result without its code"),
            _ => report.loss("content", "content without an equivalent"),
        }
    }
}

fn encode_code(language: &str, code: String, outcome: &str, output: String) -> [Value; 2] {
    let id = id("srvtoolu_");
    let (name, input) = match language {
        "bash" | "shell" | "sh" => ("bash_code_execution", json!({"command": code})),
        _ => ("code_execution", json!({"code": code})),
    };
    let ok = outcome == "ok";
    let (stdout, stderr) = match ok {
        true => (output, String::new()),
        false => (String::new(), output),
    };
    [
        json!({"type": "server_tool_use", "id": id, "name": name, "input": input}),
        json!({
            "type": format!("{name}_tool_result"), "tool_use_id": id,
            "content": {
                "type": format!("{name}_result"), "stdout": stdout, "stderr": stderr,
                "return_code": i32::from(!ok), "content": [],
            },
        }),
    ]
}

fn encode_hosted(
    call: ToolCall,
    result: ToolResult,
    out: &mut Vec<Value>,
    report: &mut Report,
) -> Result<()> {
    let ToolCall {
        call_id,
        tool,
        input,
        ..
    } = call;
    let call_id = call_id.unwrap_or_default();
    if let Some(server) = tool.namespace {
        let id = identifier("mcptoolu_", call_id);
        let failed = matches!(result.output, ToolOutput::Error { .. });
        let is_error = result.is_error.unwrap_or(failed);
        let text = output_text(result.output);
        out.push(json!({
            "type": "mcp_tool_use", "id": id, "name": tool.name, "server_name": server,
            "input": arguments_object(input)?,
        }));
        out.push(json!({
            "type": "mcp_tool_result", "tool_use_id": id, "is_error": is_error,
            "content": [{"type": "text", "text": text}],
        }));
        return Ok(());
    }
    let ("web_search", ToolInput::Search { queries }) = (tool.name.as_str(), input) else {
        report.loss("tools.hosted", "a hosted tool without an equivalent");
        return Ok(());
    };
    let content = match result.output {
        ToolOutput::Parts(parts) => {
            report.loss(
                "web_search.encrypted_content",
                "the results cannot be replayed to Claude",
            );
            let results = parts.into_iter().filter_map(|part| match part.body {
                Content::SearchResult { title, source, .. } => Some(json!({
                    "type": "web_search_result", "title": title, "url": source,
                    "encrypted_content": "",
                })),
                _ => None,
            });
            results.collect()
        }
        _ => json!({"type": "web_search_tool_result_error", "error_code": "unavailable"}),
    };
    let id = identifier("srvtoolu_", call_id);
    out.push(json!({
        "type": "server_tool_use", "id": id, "name": "web_search",
        "input": {"query": queries.join("\n")},
    }));
    out.push(json!({"type": "web_search_tool_result", "tool_use_id": id, "content": content}));
    Ok(())
}

/// Claude accepts fewer characters in IDs than others use. The client sends the ID back
/// with the result, so the same source always gives the same ID.
fn identifier(prefix: &str, id: String) -> String {
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    // Claude also checks the prefix of its hosted tools.
    let named = prefix == "toolu_" || id.starts_with(prefix);
    if named && !id.is_empty() && id.bytes().all(valid) {
        return id;
    }
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("{prefix}{hex}")
}

fn encode_citations(citations: Vec<Citation>, text: &str, report: &mut Report) -> Vec<Value> {
    let citations = citations.into_iter().filter_map(|citation| {
        let part = citation.target.as_ref().is_some_and(|target| {
            whole(text).is_none_or(|whole| (whole.start, whole.end) != (target.start, target.end))
        });
        if part {
            report.loss("citations.position", "Claude cites for the whole block");
        }
        let quoted = citation
            .quoted_text
            .clone()
            .or_else(|| cited(&citation, text).map(str::to_owned))
            .unwrap_or_default();
        Some(match citation.source {
            CitationSource::Url { url, title } => json!({
                "type": "web_search_result_location", "url": url, "title": title,
                "cited_text": quoted, "encrypted_index": "",
            }),
            CitationSource::SearchResult {
                index,
                source,
                span,
            } => {
                let (start, end) = span.map_or((0, 1), |span| (span.start, span.end));
                json!({
                    "type": "search_result_location", "source": source, "title": null,
                    "search_result_index": index, "cited_text": quoted,
                    "start_block_index": start, "end_block_index": end,
                })
            }
            CitationSource::Document { index, title, span } => {
                encode_document(index, title, span, quoted, report)?
            }
            CitationSource::File { .. } => {
                report.loss("citations", "Claude only cites documents of the request");
                return None;
            }
        })
    });
    citations.collect()
}

fn encode_document(
    index: usize,
    title: Option<String>,
    span: Span,
    quoted: String,
    report: &mut Report,
) -> Option<Value> {
    let (kind, start, end) = match span.unit {
        Unit::Character => ("char_location", "start_char_index", "end_char_index"),
        Unit::Page => ("page_location", "start_page_number", "end_page_number"),
        Unit::Block => (
            "content_block_location",
            "start_block_index",
            "end_block_index",
        ),
        Unit::Utf8Byte | Unit::Millisecond => {
            report.loss("citations", "a position Claude cannot express");
            return None;
        }
    };
    let mut native = json!({
        "type": kind, "document_index": index, "document_title": title, "cited_text": quoted,
    });
    native[start] = span.start.into();
    native[end] = span.end.into();
    Some(native)
}
