//! Claude content is one ordered list of blocks.
use super::{
    Options, Report, Result,
    cite::{Listing, RESULTS, SOURCES},
    error, id,
    items::{
        self, abnormal, arguments_object, finish_of, flat_name, for_client, output_text,
        take_result, unseal, visible, whole,
    },
    single, transcript, usage,
};
use crate::generation::hosted::{self, identifier};
use gyrcora_ir::generation::{
    Citation, CitationSource, Content, Finish, Item, ItemBody, Output, Part, Thought, ToolCall,
    ToolInput, ToolOutput, ToolResult, Unit, Usage,
};
use gyrcora_protocol::Dialect;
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
    let mut answer = Answer {
        content: Vec::new(),
        sources: Listing::default(),
        listed: !options.structured,
    };
    let mut items: Vec<_> = candidate.items.into_iter().map(Some).collect();
    for at in 0..items.len() {
        let Some(item) = items[at].take() else {
            continue;
        };
        encode_item(item, &mut items, &mut answer, options, report)?;
    }
    for citation in &candidate.grounding {
        answer.list(citation, report);
    }
    answer.flush(SOURCES);
    let content = answer.content;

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

struct Answer {
    content: Vec<Value>,
    /// Sources Claude's citations cannot carry.
    sources: Listing,
    /// Text next to a structured answer would break it.
    listed: bool,
}

impl Answer {
    fn list(&mut self, citation: &Citation, report: &mut Report) {
        unverified(self.listed, report);
        if self.listed {
            self.sources.cite(citation);
        }
    }

    /// The answer itself is not touched, the sources are a block of their own.
    fn flush(&mut self, heading: &str) {
        if let Some(text) = self.sources.take(heading) {
            self.content.push(json!({"type": "text", "text": text}));
        }
    }
}

pub(crate) fn unverified(listed: bool, report: &mut Report) {
    report.loss(
        "citations",
        match listed {
            true => "sources without a credential of Claude are listed as text",
            false => "sources without a credential of Claude cannot be shown",
        },
    );
}

fn encode_item(
    item: Item,
    rest: &mut [Option<Item>],
    answer: &mut Answer,
    options: &Options,
    report: &mut Report,
) -> Result<()> {
    let out = &mut answer.content;
    match item.body {
        ItemBody::Reasoning(thought) => out.extend(encode_thought(thought, report)),
        ItemBody::ToolCall(call) if for_client(&call) => {
            if call.signature.is_some() {
                report.loss("signature", "Claude does not sign tool calls");
            }
            let id = call.call_id.unwrap_or_else(|| id("toolu_"));
            let input = arguments_object(call.input)?;
            // A turn that waits for tools ends with their calls.
            answer.flush(SOURCES);
            answer.content.push(json!({
                "type": "tool_use", "id": call_id(id),
                "name": flat_name(call.tool), "input": input,
            }));
        }
        ItemBody::ToolCall(call) => {
            // A hosted call without its result makes the message invalid as history.
            let result = take_result(rest, call.call_id.as_ref());
            match result {
                Some(result) => {
                    if call.signature.is_some() || result.signature.is_some() {
                        report.loss("signature", "Claude does not sign hosted tools");
                    }
                    encode_hosted(call, result, answer, options, report)?;
                }
                None => report.loss("tools.hosted", "a hosted tool call without its result"),
            }
        }
        ItemBody::ToolResult(_) => {
            report.loss("tools.hosted", "a hosted tool result without its call");
        }
        ItemBody::Message(message) => encode_parts(message.content, answer, report),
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

fn encode_parts(parts: Vec<Part>, answer: &mut Answer, report: &mut Report) {
    let mut parts = parts.into_iter().peekable();
    while let Some(part) = parts.next() {
        if part.signature.is_some() {
            report.loss("signature", "Claude does not sign text");
        }
        match part.body {
            // Claude rejects empty text in later requests.
            Content::Text(text) => {
                let mut citations = Vec::new();
                for citation in &part.citations {
                    match encode_citation(citation, report).filter(|_| !text.is_empty()) {
                        Some(native) => {
                            if citation.target != whole(&text) {
                                let reason = "Claude cites for the whole block";
                                report.loss("citations.position", reason);
                            }
                            citations.push(native);
                        }
                        None => answer.list(citation, report),
                    }
                }
                if text.is_empty() {
                    continue;
                }
                let mut block = json!({"type": "text", "text": text});
                if !citations.is_empty() {
                    block["citations"] = citations.into();
                }
                answer.content.push(block);
            }
            Content::Refusal(text) => {
                report.loss("refusal", "the refusal reads as ordinary text");
                if !text.is_empty() {
                    answer.content.push(json!({"type": "text", "text": text}));
                }
            }
            Content::Media(attachment) => {
                if let Some(text) = transcript(*attachment, report) {
                    answer.content.push(json!({"type": "text", "text": text}));
                }
            }
            Content::ExecutableCode { language, code } => {
                let next = parts.next_if(|next| matches!(next.body, Content::CodeResult { .. }));
                match next.map(|next| next.body) {
                    Some(Content::CodeResult { outcome, output }) => {
                        let blocks = encode_code(&language, code, &outcome, output);
                        answer.content.extend(blocks);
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
    answer: &mut Answer,
    options: &Options,
    report: &mut Report,
) -> Result<()> {
    let ToolCall {
        call_id,
        tool,
        input,
        ..
    } = call;
    let out = &mut answer.content;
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
    if tool.name == hosted::SEARCH {
        let found = hosted::references(result.output).map(|found| {
            let found = found.into_iter();
            found
                .map(|found| options.tools.source(found).tool.name)
                .collect()
        });
        out.extend(hosted::claude_search(
            identifier("srvtoolu_", call_id),
            options.searchable.claude(),
            arguments_object(input)?,
            found,
        ));
        return Ok(());
    }
    let ("web_search", ToolInput::Search { queries }) = (tool.name.as_str(), input) else {
        report.loss("tools.hosted", "a hosted tool without an equivalent");
        return Ok(());
    };
    let content = match result.output {
        ToolOutput::Parts(parts) => {
            let results = parts.iter().filter_map(|part| match &part.body {
                Content::SearchResult {
                    title,
                    source,
                    encrypted,
                    ..
                } => Some((title, source, unseal(encrypted, Dialect::Claude))),
                _ => None,
            });
            let results: Vec<_> = results.collect();
            // Claude rejects a history with results it did not issue.
            if results.iter().any(|(_, _, encrypted)| encrypted.is_none()) {
                report.loss(
                    "web_search.encrypted_content",
                    "search results without a credential of Claude are listed as text",
                );
                let mut found = Listing::default();
                for (title, source, _) in results {
                    found.add(Some(title), Some(source), None);
                }
                if answer.listed
                    && let Some(text) = found.take(RESULTS)
                {
                    out.push(json!({"type": "text", "text": text}));
                }
                return Ok(());
            }
            let results = results.into_iter().map(|(title, source, encrypted)| {
                json!({
                    "type": "web_search_result", "title": title, "url": source,
                    "encrypted_content": encrypted,
                })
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

/// The ID that a client sees for a call.
pub(crate) fn call_id(id: String) -> String {
    identifier("toolu_", id)
}

/// A citation Claude accepts in a later request. It checks its own credential on web
/// results, and requires the cited content for all kinds.
pub(crate) fn encode_citation(citation: &Citation, report: &mut Report) -> Option<Value> {
    let quoted = citation.quoted_text.as_deref()?;
    match &citation.source {
        CitationSource::Url { url, title } => {
            let encrypted = unseal(&citation.replay, Dialect::Claude)?;
            Some(json!({
                "type": "web_search_result_location", "url": url, "title": title,
                "cited_text": quoted, "encrypted_index": encrypted,
            }))
        }
        CitationSource::SearchResult {
            index,
            source,
            title,
            span: Some(span),
        } => Some(json!({
            "type": "search_result_location", "source": source, "title": title,
            "search_result_index": index, "cited_text": quoted,
            "start_block_index": span.start, "end_block_index": span.end,
        })),
        CitationSource::Document {
            index,
            title,
            file_id,
            span,
        } => {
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
                "type": kind, "document_index": index, "document_title": title,
                "file_id": file_id, "cited_text": quoted,
            });
            native[start] = span.start.into();
            native[end] = span.end.into();
            Some(native)
        }
        CitationSource::File { .. } | CitationSource::SearchResult { span: None, .. } => None,
    }
}
