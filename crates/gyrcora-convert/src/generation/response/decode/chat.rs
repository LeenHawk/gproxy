//! Chat keeps reasoning, text and tool calls apart, so their order is the usual one.
use super::{
    Report, Result, error,
    fields::Fields,
    items::{self, call, created_at, item, message, name, part, seal, text, thought},
    media, usage,
};
use bytes::Bytes;
use gyrcora_ir::generation::{
    Candidate, Citation, CitationSource, Content, Finish, Item, ItemBody, Logprob, Output, Span,
    Thought, Token, ToolCall, ToolInput, Unit,
};
use gyrcora_protocol::Dialect;
use serde_json::Value;

pub(in crate::generation::response) fn decode(body: Value, report: &mut Report) -> Result<Output> {
    let mut body = Fields::new(body, "response")?;
    let mut candidates = Vec::new();
    for (position, choice) in body.list("choices")?.into_iter().enumerate() {
        candidates.push(decode_choice(choice, position, report)?);
    }
    let output = Output {
        id: body.string("id")?,
        model: body.string("model")?,
        created_at: created_at(body.take("created")),
        candidates,
        usage: usage::decode(Dialect::OpenAiChat, body.take("usage"), report)?,
        service_tier: body.string("service_tier")?,
        ..Output::default()
    };
    body.lost(
        &["moderation"],
        "moderation results have no equivalent",
        report,
    );
    body.ignored(
        &["system_fingerprint", "metadata"],
        "does not affect the answer",
        report,
    );
    body.skip(&["object"]);
    body.finish(report);
    Ok(output)
}

fn decode_choice(choice: Value, position: usize, report: &mut Report) -> Result<Candidate> {
    let mut choice = Fields::new(choice, "choices")?;
    let finish = match choice.need("finish_reason")?.as_str() {
        "stop" => Finish::EndTurn,
        "length" => Finish::TokenLimit,
        "tool_calls" | "function_call" => Finish::ToolCalls,
        "content_filter" => Finish::Safety,
        other => Finish::Other(other.into()),
    };
    let message = choice
        .take("message")
        .ok_or_else(|| error("choices.message", "required field is missing"))?;
    let index = choice.index("index")?.unwrap_or(position);
    let mut candidate = items::candidate(index, decode_message(message, report)?, finish);
    if let Some(mut logprobs) = choice.object("logprobs", "choices.logprobs")? {
        for token in logprobs.list("content")? {
            candidate.logprobs.push(decode_logprob(token)?);
        }
        logprobs.lost(
            &["refusal"],
            "refusal probabilities have no equivalent",
            report,
        );
        logprobs.finish(report);
    }
    choice.finish(report);
    Ok(candidate)
}

/// Responses reports token probabilities in the same form.
pub(super) fn decode_logprob(value: Value) -> Result<Logprob> {
    fn token(fields: &mut Fields) -> Result<Token> {
        let bytes = fields.take("bytes").and_then(|bytes| {
            let bytes = bytes.as_array()?.iter();
            bytes
                .map(|byte| u8::try_from(byte.as_u64()?).ok())
                .collect::<Option<Vec<_>>>()
        });
        Ok(Token {
            text: fields.text("token")?,
            bytes: bytes.map(Bytes::from),
            logprob: fields
                .take("logprob")
                .and_then(|logprob| logprob.as_f64())
                .ok_or_else(|| error("logprobs.logprob", "expected a number"))?,
        })
    }
    let mut fields = Fields::new(value, "logprobs")?;
    let mut alternatives = Vec::new();
    for value in fields.list("top_logprobs")? {
        alternatives.push(token(&mut Fields::new(value, "logprobs.top_logprobs")?)?);
    }
    Ok(Logprob {
        token: token(&mut fields)?,
        alternatives,
    })
}

fn decode_message(value: Value, report: &mut Report) -> Result<Vec<Item>> {
    let mut fields = Fields::new(value, "choices.message")?;
    let mut out = Vec::new();

    let mut signed = Vec::new();
    for detail in fields.list("reasoning_details")? {
        decode_detail(detail, &mut out, &mut signed, report)?;
    }
    // The plain fields repeat what the details already hold.
    let plain = fields.string("reasoning_content")?;
    let plain = plain
        .filter(|text| !text.is_empty())
        .or(fields.string("reasoning")?);
    if let Some(plain) = plain.filter(|text| !text.is_empty()) {
        let readable = |item: &Item| {
            matches!(&item.body, ItemBody::Reasoning(thought)
                if !thought.text.is_empty() || !thought.summary.is_empty())
        };
        if !out.iter().any(readable) {
            // Details can hold only the credential of this text.
            match out.first_mut().map(|item| &mut item.body) {
                Some(ItemBody::Reasoning(first)) if is_credential(first) => {
                    first.text.push(plain);
                }
                _ => out.insert(
                    0,
                    item(ItemBody::Reasoning(Thought {
                        text: vec![plain],
                        ..thought()
                    })),
                ),
            }
        }
    }

    let mut content = match fields.take("content") {
        None => String::new(),
        Some(Value::String(content)) => content,
        Some(Value::Array(parts)) => {
            let texts = parts
                .iter()
                .filter_map(|part| part.get("text")?.as_str())
                .collect::<Vec<_>>();
            if texts.len() < parts.len() {
                report.loss("choices.message.content", "content parts other than text");
            }
            texts.concat()
        }
        Some(_) => return Err(error("choices.message.content", "expected a string")),
    };
    let mut citations = Vec::new();
    for annotation in fields.list("annotations")? {
        citations.extend(decode_annotation(annotation, report)?);
    }
    let mut parts = Vec::new();
    // A stream sends the citations apart from the text they refer to.
    if !content.is_empty() || !citations.is_empty() {
        let mut part = text(std::mem::take(&mut content));
        part.citations = citations;
        parts.push(part);
    }
    let refusal = fields.text("refusal")?;
    if !refusal.is_empty() {
        parts.push(part(Content::Refusal(refusal)));
    }
    if let Some(mut audio) = fields.object("audio", "choices.message.audio")? {
        let data = media::inline(
            Some("audio/*".into()),
            &audio.need("data")?,
            "choices.message.audio.data",
        )?;
        let mut attachment = media::attachment(data);
        attachment.transcript = audio.string("transcript")?;
        parts.push(part(Content::Media(Box::new(attachment))));
        // The ID refers to audio held by the upstream.
        audio.skip(&["id", "expires_at"]);
        audio.finish(report);
    }
    if !parts.is_empty() {
        out.push(item(ItemBody::Message(message(parts))));
    }

    if let Some(mut function) = fields.object("function_call", "choices.message.function_call")? {
        let input = ToolInput::Arguments(function.text("arguments")?.into());
        let legacy = call(None, name(function.need("name")?), input);
        out.push(item(ItemBody::ToolCall(legacy)));
        function.finish(report);
    }
    for value in fields.list("tool_calls")? {
        let mut call = decode_call(value, report)?;
        if let Some(at) = signed
            .iter()
            .position(|(id, _)| Some(id) == call.call_id.as_ref())
        {
            call.signature = seal(Dialect::Gemini, signed.swap_remove(at).1);
        }
        out.push(item(ItemBody::ToolCall(call)));
    }
    // A stream sends the credential before or without its call.
    for (_, data) in signed {
        let orphan = ItemBody::Reasoning(Thought {
            encrypted: seal(Dialect::Gemini, data),
            ..thought()
        });
        out.insert(0, item(orphan));
    }
    fields.skip(&["role"]);
    fields.finish(report);
    Ok(out)
}

fn is_credential(thought: &Thought) -> bool {
    thought.encrypted.is_some() && thought.redacted.is_none()
}

fn decode_call(value: Value, report: &mut Report) -> Result<ToolCall> {
    let mut fields = Fields::new(value, "tool_calls")?;
    let id = fields.string("id")?.filter(|id| !id.is_empty());
    let call = if let Some(mut custom) = fields.object("custom", "tool_calls.custom")? {
        let input = ToolInput::Text(custom.text("input")?);
        call(id, name(custom.need("name")?), input)
    } else {
        let function = fields.object("function", "tool_calls.function")?;
        let mut function =
            function.ok_or_else(|| error("tool_calls.function", "required field is missing"))?;
        let input = match function.take("arguments") {
            // Some servers send the object itself.
            Some(value @ Value::Object(_)) => ToolInput::Object(items::json_bytes(&value)),
            Some(Value::String(arguments)) => ToolInput::Arguments(arguments.into()),
            None => ToolInput::Arguments(Bytes::new()),
            Some(_) => return Err(error("tool_calls.function.arguments", "expected a string")),
        };
        let call = call(id, name(function.need("name")?), input);
        function.finish(report);
        call
    };
    fields.skip(&["type", "index"]);
    fields.finish(report);
    Ok(call)
}

fn decode_annotation(value: Value, report: &mut Report) -> Result<Option<Citation>> {
    let mut fields = Fields::new(value, "annotations")?;
    let Some(mut citation) = fields.object("url_citation", "annotations.url_citation")? else {
        report.loss("annotations", "unknown citation type");
        return Ok(None);
    };
    let span = citation
        .count("start_index")?
        .zip(citation.count("end_index")?);
    let out = Citation {
        target: span
            .filter(|(start, end)| start < end)
            .map(|(start, end)| Span {
                start,
                end,
                unit: Unit::Character,
            }),
        source: CitationSource::Url {
            url: citation.need("url")?,
            title: citation.string("title")?,
        },
        // An extension of OpenRouter.
        quoted_text: citation.string("content")?,
        replay: None,
    };
    citation.finish(report);
    Ok(Some(out))
}

/// `format` names the protocol that issued the credential.
fn decode_detail(
    value: Value,
    out: &mut Vec<Item>,
    signed: &mut Vec<(String, String)>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::new(value, "reasoning_details")?;
    let kind = fields.need("type")?;
    let id = fields.string("id")?;
    let origin = match fields.string("format")?.as_deref() {
        Some("anthropic-claude-v1") => Some(Dialect::Claude),
        Some("google-gemini-v1") => Some(Dialect::Gemini),
        Some("openai-responses-v1") => Some(Dialect::OpenAiResponses),
        _ => None,
    };
    let body = fields.text("text")?;
    let summary = fields.text("summary")?;
    let signature = fields.text("signature")?;
    let data = fields.text("data")?;
    fields.skip(&["index"]);
    fields.finish(report);
    if origin.is_none() && !(signature.is_empty() && data.is_empty()) {
        report.loss("reasoning_details", "credential of unknown origin");
    }
    let protect = |value: String| seal(origin?, value);

    let encrypted = kind == "reasoning.encrypted";
    // Gemini signs calls, and the detail names the call it belongs to.
    if encrypted
        && origin == Some(Dialect::Gemini)
        && let Some(id) = id.clone()
    {
        signed.push((id, data));
        return Ok(());
    }
    // One OpenAI reasoning item is spread over several details with the same ID.
    let known = out
        .iter()
        .position(|item| id.is_some() && item.id == id)
        .unwrap_or_else(|| {
            let mut fresh = item(ItemBody::Reasoning(thought()));
            fresh.id = id;
            out.push(fresh);
            out.len() - 1
        });
    if let ItemBody::Reasoning(thought) = &mut out[known].body {
        if !body.is_empty() {
            thought.text.push(body);
        }
        if !summary.is_empty() {
            thought.summary.push(summary);
        }
        if encrypted && origin == Some(Dialect::Claude) {
            thought.redacted = protect(data);
        } else if encrypted {
            thought.encrypted = protect(data);
        } else if !signature.is_empty() {
            thought.encrypted = protect(signature);
        }
    }
    Ok(())
}
