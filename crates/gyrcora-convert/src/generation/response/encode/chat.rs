//! Chat keeps text, reasoning and tool calls in separate fields of one message.
use super::{
    Options, Report, Result, cite, id,
    items::{
        self, abnormal, arguments_text, characters, finish_of, flat_name, for_client, link, unseal,
        visible,
    },
    logprob, media, transcript, usage,
};
use gyrcora_ir::generation::{
    Candidate, Citation, Content, Finish, ItemBody, Output, Thought, ToolCall, ToolInput,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn encode(
    output: Output,
    options: &Options,
    report: &mut Report,
) -> Result<Value> {
    let created = items::created(output.created_at);
    let mut choices = Vec::with_capacity(output.candidates.len());
    for candidate in output.candidates {
        choices.push(encode_candidate(candidate, created, report)?);
    }
    let mut body = json!({
        "id": options.response_id, "object": "chat.completion", "created": created,
        "model": options.model, "choices": choices,
    });
    match output.usage {
        Some(counts) => {
            let counts = usage::encode(Dialect::OpenAiChat, counts, report)?;
            if !counts.is_null() {
                body["usage"] = counts;
            }
        }
        // Stream encoders report this at the end.
        None if !options.stream => report.loss("usage", "the upstream did not report usage"),
        None => {}
    }
    if let Some(tier) = items::openai_tier(output.service_tier, report) {
        body["service_tier"] = tier.into();
    }
    Ok(body)
}

#[derive(Default)]
struct Answer {
    content: String,
    refusal: String,
    reasoning: String,
    annotations: Vec<Value>,
    calls: Vec<Value>,
    details: Vec<Value>,
    /// The details hold more than the readable reasoning.
    credentials: bool,
    audio: Option<Value>,
}

fn encode_candidate(mut candidate: Candidate, created: u64, report: &mut Report) -> Result<Value> {
    let finish = finish_of(&mut candidate)?;
    let reason = match &finish {
        Finish::EndTurn => "stop",
        Finish::StopSequence(_) => {
            report.loss("stop_sequence", "the client cannot tell which one matched");
            "stop"
        }
        Finish::TokenLimit => "length",
        Finish::ContextLimit => {
            report.loss("finish", "the context limit reads as the output limit");
            "length"
        }
        Finish::ToolCalls => "tool_calls",
        Finish::Safety | Finish::Refusal => "content_filter",
        Finish::PauseTurn
        | Finish::Compacted
        | Finish::SchemaFailed
        | Finish::InvalidToolCall
        | Finish::Other(_) => return Err(abnormal(&finish)),
    };
    let mut answer = Answer::default();
    for item in std::mem::take(&mut candidate.items) {
        match item.body {
            ItemBody::Reasoning(thought) => answer.reason(item.id, thought, report),
            ItemBody::ToolCall(call) if for_client(&call) => answer.call(call, report)?,
            ItemBody::ToolCall(_) | ItemBody::ToolResult(_) => {
                report.loss(
                    "tools.hosted",
                    "the client cannot show hosted tool activity",
                );
            }
            ItemBody::Message(message) => {
                for part in message.content {
                    if part.signature.is_some() {
                        report.loss("signature", "the client cannot carry signatures on text");
                    }
                    if !answer.calls.is_empty() {
                        report.loss("content", "text after a tool call moves before it");
                    }
                    match part.body {
                        Content::Text(text) => {
                            answer.cite(&part.citations, &text, report);
                            answer.content.push_str(&text);
                        }
                        Content::Refusal(text) => answer.refusal.push_str(&text),
                        Content::Media(attachment)
                            if answer.audio.is_none() && media::is(&attachment.media, "audio") =>
                        {
                            let transcript = attachment.transcript.unwrap_or_default();
                            answer.audio = media::bytes(&attachment.media).map(|data| {
                                json!({
                                    "id": id("audio_"), "data": media::base64(data),
                                    "expires_at": created, "transcript": transcript,
                                })
                            });
                            report.loss("audio.id", "the audio cannot be referred to later");
                        }
                        Content::Media(attachment) => {
                            if let Some(text) = transcript(*attachment, report) {
                                answer.content.push_str(&text);
                            }
                        }
                        _ => report.loss("content", "the client cannot show hosted code"),
                    }
                }
            }
            ItemBody::Compaction { .. } => {
                report.loss("compaction", "the client cannot carry compacted history");
            }
            _ => report.loss("output", "an item without an equivalent"),
        }
    }
    answer.cite(&candidate.grounding, "", report);

    let text = |text: String| (!text.is_empty()).then_some(text);
    let mut message = json!({
        "role": "assistant", "content": text(answer.content), "refusal": text(answer.refusal),
    });
    if !answer.reasoning.is_empty() {
        message["reasoning_content"] = answer.reasoning.into();
    }
    // Without a credential the details only repeat the text.
    if answer.credentials {
        message["reasoning_details"] = answer.details.into();
    }
    for (key, list) in [
        ("annotations", answer.annotations),
        ("tool_calls", answer.calls),
    ] {
        if !list.is_empty() {
            message[key] = list.into();
        }
    }
    if let Some(audio) = answer.audio {
        message["audio"] = audio;
    }
    let logprobs = match candidate.logprobs.is_empty() {
        true => Value::Null,
        false => {
            let content: Vec<_> = candidate.logprobs.iter().map(logprob).collect();
            json!({"content": content, "refusal": null})
        }
    };
    Ok(json!({
        "index": candidate.index, "message": message, "logprobs": logprobs,
        "finish_reason": reason,
    }))
}

impl Answer {
    fn reason(&mut self, id: Option<String>, thought: Thought, report: &mut Report) {
        let text = visible(&thought, report);
        if !self.reasoning.is_empty() && !text.is_empty() {
            self.reasoning.push_str("\n\n");
        }
        self.reasoning.push_str(&text);

        let claude = unseal(&thought.encrypted, Dialect::Claude);
        let gemini = unseal(&thought.encrypted, Dialect::Gemini);
        let openai = unseal(&thought.encrypted, Dialect::OpenAiResponses);
        let (format, signature) = match (claude, gemini) {
            (Some(signature), _) => ("anthropic-claude-v1", Some(signature)),
            (_, Some(signature)) => ("google-gemini-v1", Some(signature)),
            _ if openai.is_some() => ("openai-responses-v1", None),
            _ => ("unknown", None),
        };
        let raw = thought.text.concat();
        if !raw.is_empty() || signature.is_some() {
            let mut detail = json!({"type": "reasoning.text", "format": format});
            if !raw.is_empty() {
                detail["text"] = raw.into();
            }
            if let Some(signature) = signature {
                detail["signature"] = signature.into();
                self.credentials = true;
            }
            self.detail(detail, &id);
        }
        for summary in thought.summary.iter().filter(|summary| !summary.is_empty()) {
            let detail = json!({"type": "reasoning.summary", "summary": summary, "format": format});
            self.detail(detail, &id);
        }
        let redacted = unseal(&thought.redacted, Dialect::Claude);
        for (data, format) in [
            (openai, "openai-responses-v1"),
            (redacted, "anthropic-claude-v1"),
        ] {
            if let Some(data) = data {
                self.credentials = true;
                let detail = json!({"type": "reasoning.encrypted", "data": data, "format": format});
                self.detail(detail, &id);
            }
        }
    }

    fn detail(&mut self, mut detail: Value, id: &Option<String>) {
        if let Some(id) = id {
            detail["id"] = id.as_str().into();
        }
        detail["index"] = self.details.len().into();
        self.details.push(detail);
    }

    fn call(&mut self, call: ToolCall, report: &mut Report) -> Result<()> {
        let id = call.call_id.unwrap_or_else(|| id("call_"));
        // Gemini signs calls. The detail names the call it belongs to.
        if let Some(data) = unseal(&call.signature, Dialect::Gemini) {
            self.credentials = true;
            let detail = json!({
                "type": "reasoning.encrypted", "data": data, "format": "google-gemini-v1",
            });
            self.detail(detail, &Some(id.clone()));
        } else if call.signature.is_some() {
            report.loss("signature", "the client cannot carry this signature");
        }
        let name = flat_name(call.tool);
        self.calls.push(match call.input {
            ToolInput::Text(input) => json!({
                "id": id, "type": "custom", "custom": {"name": name, "input": input},
            }),
            input => json!({
                "id": id, "type": "function",
                "function": {"name": name, "arguments": arguments_text(input)?},
            }),
        });
        Ok(())
    }

    fn cite(&mut self, citations: &[Citation], text: &str, report: &mut Report) {
        if citations.is_empty() {
            return;
        }
        let before = characters(&self.content);
        for citation in citations {
            let Some(mut native) = annotation(citation, report) else {
                continue;
            };
            let (start, end) = cite::position(citation, text, report);
            native["url_citation"]["start_index"] = (before + start).into();
            native["url_citation"]["end_index"] = (before + end).into();
            self.annotations.push(native);
        }
    }
}

/// The caller adds the position, which counts from the start of the whole content.
pub(crate) fn annotation(citation: &Citation, report: &mut Report) -> Option<Value> {
    let Some((url, title)) = link(&citation.source) else {
        report.loss("citations", "the client only knows web sources");
        return None;
    };
    cite::unsealed(citation, report);
    let mut native = json!({"title": title, "url": url});
    // An extension of OpenRouter.
    if let Some(quoted) = &citation.quoted_text {
        native["content"] = quoted.as_str().into();
    }
    Some(json!({"type": "url_citation", "url_citation": native}))
}
