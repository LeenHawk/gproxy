use super::usage;
use crate::{
    Applied as Report,
    generation::{
        Options, error, id,
        response::items::{
            abnormal, arguments_object, created, encode_tier, finish_of, flat_name, flatten,
            for_client, ground, output_text, take_result, unseal, visible,
        },
    },
    interactions::{Result, content, steps},
};
use gyrcora_ir::generation::{
    Content, Finish, Item, ItemBody, Message, Output, Sealed, Status, Thought, ToolCall, ToolInput,
    ToolOutput, ToolResult,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(crate) fn encode(mut output: Output, options: &Options, report: &mut Report) -> Result<Value> {
    let status = output.status.take();
    if let Some(Status::Queued | Status::InProgress) = status {
        return Err(error("response.status", "the response has not finished"));
    }
    if output.candidates.len() > 1 {
        return Err(error("candidates", "the client has a single answer"));
    }
    let mut candidate = output.candidates.pop();
    if !output.prompt_safety.is_empty() || candidate.as_ref().is_some_and(|c| !c.safety.is_empty())
    {
        report.loss("safety", "the client has no safety ratings");
    }
    let mut native = envelope(options, output.created_at);
    let mut answered = false;
    if let Some(candidate) = &mut candidate {
        candidate.items = flatten(std::mem::take(&mut candidate.items));
        ground(candidate);
        if !candidate.grounding.is_empty() {
            report.loss("annotations", "sources without any text to cite them");
        }
        if !candidate.logprobs.is_empty() {
            report.loss("logprobs", "the client has no token probabilities");
        }
        let steps = items(std::mem::take(&mut candidate.items), report)?;
        answered = !steps.is_empty();
        if answered || !options.stream {
            native["steps"] = steps.into();
        }
    }
    let status = match (status, candidate) {
        (Some(Status::Failed(failure)), _) => {
            native["errors"] = json!([{
                "code": failure.code.unwrap_or_else(|| "internal".into()),
                "message": failure.message,
            }]);
            "failed"
        }
        (Some(Status::Cancelled), _) => "cancelled",
        (_, Some(mut candidate)) => {
            let token = candidate.continuation_token.take();
            let finish = finish_of(&mut candidate)?;
            // The last event of a stream comes after the steps were written.
            let answered = answered || options.stream;
            match token {
                Some(token) if matches!(finish, Finish::TokenLimit | Finish::PauseTurn) => {
                    native["continuation_token"] = token.into();
                    "requires_continuation"
                }
                _ => ending(finish, answered, &mut native, report)?,
            }
        }
        (_, None) => return Err(error("response", "the response has no answer")),
    };
    native["status"] = status.into();
    if let Some(counts) = output.usage
        && let Some(counts) = usage::encode(counts, report)?
    {
        native["usage"] = counts;
    }
    let tiers = ["standard", "flex", "priority"];
    if let Some(tier) = encode_tier(output.service_tier, &tiers, report) {
        native["service_tier"] = tier.into();
    }
    Ok(native)
}

/// The resource without its answer.
pub(crate) fn envelope(options: &Options, at: Option<std::time::SystemTime>) -> Value {
    // The Debug form is RFC 3339 with a Z suffix.
    let time = chrono::DateTime::from_timestamp(created(at) as i64, 0).unwrap_or_default();
    let time = format!("{time:?}");
    json!({
        "id": options.response_id, "object": "interaction", "model": options.model,
        "status": "in_progress", "created": time, "updated": time,
    })
}

fn ending(
    finish: Finish,
    answered: bool,
    native: &mut Value,
    report: &mut Report,
) -> Result<&'static str> {
    let (code, message) = match finish {
        Finish::EndTurn => return Ok("completed"),
        Finish::StopSequence(_) => {
            report.loss("stop_sequence", "the client cannot tell which one matched");
            return Ok("completed");
        }
        Finish::ToolCalls => return Ok("requires_action"),
        Finish::TokenLimit => return Ok("incomplete"),
        Finish::ContextLimit => {
            report.loss("status", "the context limit reads as the output limit");
            return Ok("incomplete");
        }
        Finish::Refusal if answered => {
            report.loss("status", "a refusal of the model reads as its answer");
            return Ok("completed");
        }
        Finish::Refusal => ("content_blocked", "the model refused to answer"),
        Finish::Safety => ("content_blocked", "the answer was stopped by a filter"),
        Finish::InvalidToolCall => (
            "malformed_function_call",
            "the model produced an invalid tool call",
        ),
        Finish::PauseTurn | Finish::Compacted | Finish::SchemaFailed | Finish::Other(_) => {
            return Err(abnormal(&finish));
        }
    };
    native["errors"] = json!([{ "code": code, "message": message }]);
    Ok("failed")
}

/// Items without calls, results or reasoning nested in their messages.
pub(crate) fn items(items: Vec<Item>, report: &mut Report) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let mut slots: Vec<_> = items.into_iter().map(Some).collect();
    for at in 0..slots.len() {
        let Some(item) = slots[at].take() else {
            continue;
        };
        match item.body {
            ItemBody::Reasoning(thought) => out.extend(encode_thought(thought, report)),
            ItemBody::ToolCall(call) if for_client(&call) => {
                let signature = own(&call.signature, report);
                let step = json!({
                    "type": "function_call",
                    "id": call.call_id.unwrap_or_else(|| id("call_")),
                    "name": flat_name(call.tool),
                    "arguments": arguments_object(call.input)?,
                });
                out.push(steps::sign(step, signature));
            }
            ItemBody::ToolCall(call) => {
                let result = take_result(&mut slots, call.call_id.as_ref());
                hosted(call, result, &mut out, report)?;
            }
            ItemBody::ToolResult(_) => {
                report.loss("tools.hosted", "a hosted tool result apart from its call");
            }
            ItemBody::Message(message) => encode_message(message, &mut out, report)?,
            ItemBody::Compaction { .. } => {
                report.loss("compaction", "the client cannot carry compacted history");
            }
            _ => report.loss("output", "an item without an equivalent"),
        }
    }
    Ok(out)
}

fn own(signature: &Option<Sealed>, report: &mut Report) -> Option<String> {
    let native = unseal(signature, Dialect::Gemini);
    if signature.is_some() && native.is_none() {
        report.loss("signature", "the credential belongs to another protocol");
    }
    native
}

fn encode_thought(thought: Thought, report: &mut Report) -> Option<Value> {
    if thought.redacted.is_some() {
        report.loss(
            "thought.redacted",
            "the credential belongs to another protocol",
        );
    }
    let signature = own(&thought.encrypted, report);
    let raw = thought.text.iter().any(|text| !text.is_empty());
    let texts = match raw {
        true => vec![visible(&thought, report)],
        false => thought.summary,
    };
    let step = steps::sign(steps::thought(texts), signature);
    (step.get("summary").is_some() || step.get("signature").is_some()).then_some(step)
}

fn encode_message(message: Message, out: &mut Vec<Value>, report: &mut Report) -> Result<()> {
    let mut content = Vec::new();
    let flush = |content: &mut Vec<Value>, out: &mut Vec<Value>| {
        if !content.is_empty() {
            let content = std::mem::take(content);
            out.push(json!({ "type": "model_output", "content": content }));
        }
    };
    let mut running = None;
    for part in message.content {
        let signature = own(&part.signature, report);
        match part.body {
            Content::ExecutableCode { language, code } => {
                flush(&mut content, out);
                let id = id("code_");
                running = steps::code(&id, language, code).map(|step| {
                    out.push(steps::sign(step, signature));
                    id
                });
                if running.is_none() {
                    report.loss("code.language", "the client only knows Python and Bash");
                }
            }
            Content::CodeResult { outcome, output } => {
                flush(&mut content, out);
                match running.take() {
                    Some(id) => {
                        let step = steps::code_result(&id, &outcome, output);
                        out.push(steps::sign(step, signature));
                    }
                    None => report.loss("code", "a result apart from its code"),
                }
            }
            _ => {
                // Text has no signature of its own, but a thought may be nothing else.
                if signature.is_some() {
                    flush(&mut content, out);
                    out.push(steps::sign(steps::thought([]), signature));
                }
                if matches!(&part.body, Content::Text(text) if text.is_empty())
                    && part.citations.is_empty()
                {
                    continue;
                }
                match content::encode(part, report)? {
                    Some(block) => content.push(block),
                    None => report.loss("content", "content without an equivalent"),
                }
            }
        }
    }
    flush(&mut content, out);
    Ok(())
}

/// Only tools that Google runs too have a step of their own.
fn hosted(
    call: ToolCall,
    result: Option<ToolResult>,
    out: &mut Vec<Value>,
    report: &mut Report,
) -> Result<()> {
    let signature = own(&call.signature, report);
    let call_id = call.call_id.unwrap_or_else(|| id("call_"));
    let failed = result.as_ref().is_some_and(|result| {
        result.is_error == Some(true) || matches!(result.output, ToolOutput::Error { .. })
    });
    let result_signature = result
        .as_ref()
        .and_then(|result| own(&result.signature, report));
    if let Some(server) = call.tool.namespace {
        let step = json!({
            "type": "mcp_server_tool_call", "id": call_id, "server_name": server,
            "name": call.tool.name, "arguments": arguments_object(call.input)?,
        });
        out.push(steps::sign(step, signature));
        if let Some(result) = result {
            let step = json!({
                "type": "mcp_server_tool_result", "call_id": call_id, "server_name": server,
                "name": call.tool.name, "result": output_text(result.output),
                "is_error": failed,
            });
            out.push(steps::sign(step, result_signature));
        }
        return Ok(());
    }
    let (call_step, result_step) = match (call.tool.name.as_str(), call.input) {
        ("web_search", ToolInput::Search { queries }) => {
            let results = result.map(|result| sources(result.output));
            (
                json!({ "type": "google_search_call", "arguments": { "queries": queries } }),
                results.map(|list| json!({ "type": "google_search_result", "result": list })),
            )
        }
        ("web_fetch", input) => {
            let input = arguments_object(input)?;
            let urls = match input.get("urls") {
                Some(urls) => urls.clone(),
                None => json!([input["url"]]),
            };
            if result.is_some() {
                report.loss("url_context_result", "only the fetched addresses are shown");
            }
            let list = urls.as_array().into_iter().flatten().map(
                |url| json!({ "url": url, "status": if failed { "error" } else { "success" } }),
            );
            let list: Value = list.collect();
            (
                json!({ "type": "url_context_call", "arguments": { "urls": urls } }),
                result.map(|_| json!({ "type": "url_context_result", "result": list })),
            )
        }
        _ => {
            report.loss("tools.hosted", "a hosted tool without an equivalent");
            return Ok(());
        }
    };
    let mut call_step = call_step;
    call_step["id"] = call_id.as_str().into();
    out.push(steps::sign(call_step, signature));
    if let Some(mut step) = result_step {
        step["call_id"] = call_id.into();
        step["is_error"] = failed.into();
        out.push(steps::sign(step, result_signature));
    }
    Ok(())
}

fn sources(output: ToolOutput) -> Vec<Value> {
    let ToolOutput::Parts(parts) = output else {
        return Vec::new();
    };
    let sources = parts.into_iter().filter_map(|part| match part.body {
        Content::SearchResult {
            title,
            source,
            content,
            ..
        } => {
            let mut native = json!({ "title": title, "url": source });
            let snippet = output_text(ToolOutput::Parts(content));
            if !snippet.is_empty() {
                native["snippet"] = snippet.into();
            }
            Some(native)
        }
        _ => None,
    });
    sources.collect()
}
