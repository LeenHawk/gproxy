//! Gemini parts are ordered. Citations and probabilities sit next to them.
use super::{
    Options, Report, Result,
    cite::{bytes, unquoted},
    items::{
        self, GATEWAY_CALL, abnormal, arguments_object, finish_of, flat_name, for_client, is_link,
        unseal, visible,
    },
    media, transcript, usage,
};
use gyrcora_ir::{
    generation::{
        Attachment, Candidate, Citation, CitationSource, Content, Finish, ItemBody, Output, Part,
        SafetyRating, Sealed, Token, ToolInput, Unit,
    },
    media::Source,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn encode(
    output: Output,
    options: &Options,
    report: &mut Report,
) -> Result<Value> {
    let mut candidates = Vec::with_capacity(output.candidates.len());
    for candidate in output.candidates {
        candidates.push(encode_candidate(candidate, report)?);
    }
    let mut body = json!({
        "candidates": candidates, "modelVersion": options.model,
        "responseId": options.response_id,
    });
    if !output.prompt_safety.is_empty() {
        body["promptFeedback"] = json!({"safetyRatings": encode_safety(output.prompt_safety)});
    }
    match output.usage {
        Some(counts) => {
            let mut counts = usage::encode(Dialect::Gemini, counts, report)?;
            let known = ["standard", "flex", "priority"];
            if !counts.is_null() {
                if let Some(tier) = items::encode_tier(output.service_tier, &known, report) {
                    counts["serviceTier"] = tier.into();
                }
                body["usageMetadata"] = counts;
            }
        }
        None if !options.stream => report.loss("usage", "the upstream did not report usage"),
        None => {}
    }
    Ok(body)
}

fn encode_candidate(mut candidate: Candidate, report: &mut Report) -> Result<Value> {
    let finish = finish_of(&mut candidate)?;
    let token = candidate.continuation_token.take();
    let mut message = None;
    let reason = match finish {
        Finish::EndTurn | Finish::ToolCalls => "STOP",
        Finish::StopSequence(_) => {
            report.loss("stop_sequence", "the client cannot tell which one matched");
            "STOP"
        }
        Finish::TokenLimit => "MAX_TOKENS",
        Finish::ContextLimit => {
            report.loss("finish", "the context limit reads as the output limit");
            "MAX_TOKENS"
        }
        Finish::Safety => "SAFETY",
        Finish::Refusal => {
            report.loss("finish", "a refusal of the model reads as a safety block");
            "SAFETY"
        }
        Finish::InvalidToolCall => "MALFORMED_FUNCTION_CALL",
        Finish::Other(raw) => {
            message = Some(raw);
            "OTHER"
        }
        // The client needs the token to continue.
        Finish::PauseTurn if token.is_some() => "CONTINUATION",
        Finish::PauseTurn | Finish::Compacted | Finish::SchemaFailed => {
            return Err(abnormal(&finish));
        }
    };

    let mut out = Answer::default();
    for item in std::mem::take(&mut candidate.items) {
        match item.body {
            ItemBody::Reasoning(thought) => {
                let text = visible(&thought, report);
                let signature = sign(&thought.encrypted, report);
                if thought.redacted.is_some() {
                    report.loss(
                        "reasoning.redacted",
                        "the credential belongs to another protocol",
                    );
                }
                if !text.is_empty() || signature.is_some() {
                    out.push(json!({"text": text, "thought": true}), signature);
                }
            }
            ItemBody::ToolCall(call) if for_client(&call) => {
                let signature = sign(&call.signature, report);
                let input = arguments_object(call.input)?;
                let mut function = json!({"name": flat_name(call.tool), "args": input});
                // Native calls have no ID unless the upstream issued one.
                if let Some(id) = call.call_id.filter(|id| !id.starts_with(GATEWAY_CALL)) {
                    function["id"] = id.into();
                }
                out.push(json!({"functionCall": function}), signature);
            }
            ItemBody::ToolCall(call) => {
                report.loss("tools.hosted", "the client sees at most the search queries");
                if let ToolInput::Search { queries } = call.input {
                    out.grounding.queries.extend(queries);
                }
            }
            ItemBody::ToolResult(_) => {
                report.loss("tools.hosted", "the client cannot show hosted tool output");
            }
            ItemBody::Message(message) => {
                for part in message.content {
                    out.part(part, report);
                }
            }
            ItemBody::Compaction { .. } => {
                report.loss("compaction", "the client cannot carry compacted history");
            }
            _ => report.loss("output", "an item without an equivalent"),
        }
    }
    for citation in std::mem::take(&mut candidate.grounding) {
        out.grounding.cite(citation, 0, 0, "", report);
    }

    let mut native = json!({
        "index": candidate.index, "finishReason": reason,
        "content": {"role": "model", "parts": out.parts},
    });
    if let Some(message) = message {
        native["finishMessage"] = message.into();
    }
    if let Some(token) = token {
        native["continuationToken"] = token.into();
    }
    if !candidate.safety.is_empty() {
        native["safetyRatings"] = encode_safety(candidate.safety);
    }
    if let Some(grounding) = out.grounding.finish() {
        native["groundingMetadata"] = grounding;
    }
    if !candidate.logprobs.is_empty() {
        let token = |token: &Token| json!({"token": token.text, "logProbability": token.logprob});
        let chosen: Vec<_> = candidate.logprobs.iter().map(|l| token(&l.token)).collect();
        let top: Vec<_> = candidate
            .logprobs
            .iter()
            .map(|l| {
                let candidates: Vec<_> = l.alternatives.iter().map(token).collect();
                json!({"candidates": candidates})
            })
            .collect();
        native["logprobsResult"] = json!({"chosenCandidates": chosen, "topCandidates": top});
    }
    Ok(native)
}

fn sign(signature: &Option<Sealed>, report: &mut Report) -> Option<String> {
    let native = unseal(signature, Dialect::Gemini);
    if signature.is_some() && native.is_none() {
        report.loss("signature", "the credential belongs to another protocol");
    }
    native
}

#[derive(Default)]
struct Answer {
    parts: Vec<Value>,
    grounding: Grounding,
}

impl Answer {
    fn push(&mut self, mut part: Value, signature: Option<String>) {
        if let Some(signature) = signature {
            part["thoughtSignature"] = signature.into();
        }
        self.parts.push(part);
    }

    fn part(&mut self, part: Part, report: &mut Report) {
        let signature = sign(&part.signature, report);
        let native = match part.body {
            Content::Text(text) => {
                for citation in part.citations {
                    let place = self.parts.len();
                    self.grounding.cite(citation, place, 0, &text, report);
                }
                if text.is_empty() && signature.is_none() {
                    return;
                }
                json!({"text": text})
            }
            Content::Refusal(text) => {
                report.loss("refusal", "the refusal reads as ordinary text");
                json!({"text": text})
            }
            Content::Media(attachment) => match blob(&attachment) {
                Some(blob) => blob,
                None => match transcript(*attachment, report) {
                    Some(text) => json!({"text": text}),
                    None => return,
                },
            },
            Content::ExecutableCode { language, code } => {
                let language = match language.as_str() {
                    "python" => "PYTHON",
                    _ => {
                        report.loss("code.language", "Gemini only names Python");
                        "LANGUAGE_UNSPECIFIED"
                    }
                };
                json!({"executableCode": {"language": language, "code": code}})
            }
            Content::CodeResult {
                outcome: result,
                output,
            } => json!({"codeExecutionResult": {"outcome": outcome(&result), "output": output}}),
            _ => return report.loss("content", "content without an equivalent"),
        };
        self.push(native, signature);
    }
}

/// Chunks are listed once and referred to by their index, also over a whole stream.
#[derive(Default)]
pub(crate) struct Grounding {
    chunks: Vec<Value>,
    supports: Vec<Value>,
    pub queries: Vec<String>,
}

impl Grounding {
    /// `text` is a part, or a piece that starts `before` bytes into the part at `place`.
    pub fn cite(
        &mut self,
        citation: Citation,
        place: usize,
        before: usize,
        text: &str,
        report: &mut Report,
    ) {
        let segment = bytes(&citation, text).map(|(start, end)| {
            json!({
                "partIndex": place, "startIndex": before + start, "endIndex": before + end,
                "text": &text[start..end],
            })
        });
        let chunk = chunk(citation, report);
        let known = self.chunks.iter().position(|known| *known == chunk);
        let chunk = known.unwrap_or_else(|| {
            self.chunks.push(chunk);
            self.chunks.len() - 1
        });
        let Some(segment) = segment else {
            return;
        };
        // One segment lists all of its sources.
        let known = self
            .supports
            .iter_mut()
            .rfind(|support| support["segment"] == segment);
        match known.and_then(|support| support["groundingChunkIndices"].as_array_mut()) {
            Some(chunks) if chunks.iter().any(|known| *known == chunk) => {}
            Some(chunks) => chunks.push(chunk.into()),
            None => self
                .supports
                .push(json!({"segment": segment, "groundingChunkIndices": [chunk]})),
        }
    }

    /// The metadata, unless there is nothing to tell.
    pub fn finish(self) -> Option<Value> {
        let mut native = serde_json::Map::new();
        let queries = self.queries.into_iter().map(Value::from).collect();
        for (key, list) in [
            ("groundingChunks", self.chunks),
            ("groundingSupports", self.supports),
            ("webSearchQueries", queries),
        ] {
            if !list.is_empty() {
                native.insert(key.into(), list.into());
            }
        }
        (!native.is_empty()).then_some(Value::Object(native))
    }
}

/// Only retrieved documents have fields for their content and page.
fn chunk(citation: Citation, report: &mut Report) -> Value {
    if let Some((url, title)) = items::link(&citation.source)
        && !matches!(citation.source, CitationSource::File { page: Some(_), .. })
    {
        unquoted(&citation, report);
        let mut web = json!({"uri": url});
        if !title.is_empty() {
            web["title"] = title.into();
        }
        return json!({"web": web});
    }
    let (address, title, page) = match citation.source {
        CitationSource::Url { url, title } => (Some(("uri", url)), title, None),
        CitationSource::SearchResult { source, title, .. } => (Some(("uri", source)), title, None),
        CitationSource::File {
            id, filename, page, ..
        } => {
            let key = match () {
                _ if id.starts_with("fileSearchStores/") => "fileSearchStore",
                _ if is_link(&id) || id.contains("://") => "uri",
                _ => "mediaId",
            };
            (Some((key, id)), filename, page)
        }
        CitationSource::Document {
            title,
            file_id,
            span,
            ..
        } => {
            let page = matches!(span.unit, Unit::Page).then_some(span.start);
            if page.is_none() {
                report.loss(
                    "citations.document",
                    "the place within the cited document is not carried",
                );
            }
            (file_id.map(|id| ("mediaId", id)), title, page)
        }
    };
    let mut context = json!({});
    if let Some((key, address)) = address {
        context[key] = address.into();
    }
    if let Some(title) = title {
        context["title"] = title.into();
    }
    if let Some(page) = page {
        context["pageNumber"] = page.into();
    }
    if let Some(text) = citation.quoted_text {
        context["text"] = text.into();
    }
    json!({"retrievedContext": context})
}

fn blob(attachment: &Attachment) -> Option<Value> {
    // The family alone, without a format, is not a valid type.
    let mime = attachment.media.content_type.as_deref();
    let mime = mime.filter(|mime| !mime.ends_with("/*"));
    match &attachment.media.source {
        Source::Inline(data) => {
            Some(json!({"inlineData": {"mimeType": mime?, "data": media::base64(data)}}))
        }
        Source::Uri(uri) => {
            let mut file = json!({"fileUri": uri});
            if let Some(mime) = mime {
                file["mimeType"] = mime.into();
            }
            Some(json!({"fileData": file}))
        }
        Source::FileId(_) | Source::Stream(_) | Source::Managed(_) => None,
    }
}

pub(in crate::generation::response) fn outcome(outcome: &str) -> &'static str {
    match outcome {
        "ok" => "OUTCOME_OK",
        "deadline_exceeded" => "OUTCOME_DEADLINE_EXCEEDED",
        _ => "OUTCOME_FAILED",
    }
}

fn encode_safety(ratings: Vec<SafetyRating>) -> Value {
    let ratings = ratings.into_iter().map(|rating| {
        let mut native = json!({
            "category": rating.category,
            "probability": rating
                .probability
                .unwrap_or_else(|| "HARM_PROBABILITY_UNSPECIFIED".into()),
        });
        if let Some(severity) = rating.severity {
            native["severity"] = severity.into();
        }
        if let Some(blocked) = rating.blocked {
            native["blocked"] = blocked.into();
        }
        native
    });
    ratings.collect()
}
