//! Gemini parts are ordered. Citations and probabilities sit next to them.
use super::{
    Report, Result, error,
    fields::Fields,
    items::{
        self, Items, byte_range, call, character_range, hosted, json_bytes, name, part, seal,
        thought,
    },
    media, usage,
};
use gpmux_ir::{
    generation::{
        Attachment, Candidate, Citation, CitationSource, Content, Finish, Item, ItemBody, Logprob,
        Output, Part, SafetyRating, Span, Thought, Token, ToolCall, ToolInput, Unit,
    },
    media::{Media, Source},
};
use gpmux_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn decode(body: Value, report: &mut Report) -> Result<Output> {
    let mut body = Fields::new(body, "response")?;
    let mut candidates = Vec::new();
    for (position, candidate) in body.list("candidates")?.into_iter().enumerate() {
        candidates.push(decode_candidate(candidate, position, report)?);
    }
    let mut prompt_safety = Vec::new();
    if let Some(mut feedback) = body.object("promptFeedback", "promptFeedback")? {
        prompt_safety = decode_safety(feedback.list("safetyRatings")?)?;
        let reason = feedback.string("blockReason")?;
        // A blocked prompt has no candidate. Other protocols show a filtered answer.
        if candidates.is_empty() && reason.is_some() {
            candidates.push(items::candidate(0, Vec::new(), Finish::Safety));
        }
        feedback.finish(report);
    }
    let usage = body.take("usageMetadata");
    let tier = usage
        .as_ref()
        .and_then(|usage| usage.get("serviceTier")?.as_str())
        .map(str::to_owned);
    let output = Output {
        id: body.string("responseId")?,
        model: body.string("modelVersion")?,
        candidates,
        prompt_safety,
        service_tier: items::decode_tier(tier),
        usage: usage::decode(Dialect::Gemini, usage, report)?,
        ..Output::default()
    };
    body.ignored(&["modelStatus"], "describes the upstream model", report);
    body.skip(&["createTime"]);
    body.finish(report);
    Ok(output)
}

fn decode_candidate(value: Value, position: usize, report: &mut Report) -> Result<Candidate> {
    let mut fields = Fields::new(value, "candidates")?;
    let mut out = Items::default();
    // The place of each text part among all parts, to find what a citation refers to.
    let mut texts = Vec::new();
    if let Some(mut content) = fields.object("content", "candidates.content")? {
        let parts = match content.take("parts") {
            None => Vec::new(),
            Some(Value::Array(parts)) => parts,
            Some(part) => vec![part],
        };
        for (index, part) in parts.into_iter().enumerate() {
            if decode_part(part, &mut out, report)? {
                texts.push(index);
            }
        }
        content.skip(&["role"]);
        content.finish(report);
    }
    let finish = match fields.need("finishReason")?.as_str() {
        "STOP" => Finish::EndTurn,
        "MAX_TOKENS" => Finish::TokenLimit,
        "CONTINUATION" => Finish::PauseTurn,
        "SAFETY" => Finish::Safety,
        "RECITATION"
        | "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_RECITATION" => {
            report.loss("finishReason", "all content filters read the same");
            Finish::Safety
        }
        "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" | "TOO_MANY_TOOL_CALLS" => {
            Finish::InvalidToolCall
        }
        other => Finish::Other(other.into()),
    };
    let index = fields.index("index")?.unwrap_or(position);
    let mut candidate = items::candidate(index, out.finish(), finish);
    candidate.continuation_token = fields.string("continuationToken")?;
    candidate.safety = decode_safety(fields.list("safetyRatings")?)?;
    if let Some(result) = fields.object("logprobsResult", "logprobsResult")? {
        candidate.logprobs = decode_logprobs(result)?;
    }
    if let Some(grounding) = fields.object("groundingMetadata", "groundingMetadata")? {
        decode_grounding(grounding, &mut candidate, &texts, report)?;
    }
    if let Some(mut metadata) = fields.object("citationMetadata", "citationMetadata")? {
        let mut sources = metadata.list("citationSources")?;
        sources.extend(metadata.list("citations")?);
        for source in sources {
            let mut source = Fields::new(source, "citationMetadata.citationSources")?;
            let start = source.count("startIndex")?.unwrap_or_default();
            let end = source.count("endIndex")?.unwrap_or_default();
            source.lost(&["license"], "the client has no license field", report);
            if let Some(url) = source.string("uri")? {
                let citation = Citation {
                    target: span(start, end),
                    source: CitationSource::Url {
                        url,
                        title: source.string("title")?,
                    },
                    quoted_text: None,
                };
                cite(&mut candidate, citation, None, 0, &texts);
            }
        }
    }
    fields.lost(
        &[
            "finishMessage",
            "groundingAttributions",
            "urlContextMetadata",
        ],
        "has no equivalent in other protocols",
        report,
    );
    fields.ignored(
        &["avgLogprobs", "tokenCount"],
        "follows from other fields",
        report,
    );
    fields.finish(report);
    Ok(candidate)
}

/// Return whether the part is visible text.
fn decode_part(value: Value, out: &mut Items, report: &mut Report) -> Result<bool> {
    let mut fields = Fields::new(value, "parts")?;
    let mut signature = seal(Dialect::Gemini, fields.text("thoughtSignature")?);
    let hidden = fields.flag("thought") == Some(true);
    let body = fields.string("text")?;
    let mut visible = false;
    if let Some(mut function) = fields.object("functionCall", "parts.functionCall")? {
        let args = function.take("args").unwrap_or_else(|| json!({}));
        if !args.is_object() {
            return Err(error("parts.functionCall.args", "expected an object"));
        }
        let id = function.string("id")?.filter(|id| !id.is_empty());
        let input = ToolInput::Object(json_bytes(&args));
        out.body(ItemBody::ToolCall(ToolCall {
            signature: signature.take(),
            ..call(id, name(function.need("name")?), input)
        }));
        function.finish(report);
    } else if let Some(mut tool) = fields.object("toolCall", "parts.toolCall")? {
        let args = tool.take("args").unwrap_or_else(|| json!({}));
        let kind = match tool.string("toolName")? {
            Some(name) => name,
            None => tool.need("toolType")?.to_ascii_lowercase(),
        };
        let query = args.get("query").and_then(Value::as_str);
        let queries = args.get("queries").and_then(Value::as_array);
        let queries: Vec<String> = queries
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(query)
            .map(str::to_owned)
            .collect();
        let (kind, input) = match kind.as_str() {
            "google_search_web" | "google_search" => {
                ("web_search".to_owned(), ToolInput::Search { queries })
            }
            _ => (kind, ToolInput::Object(json_bytes(&args))),
        };
        out.body(ItemBody::ToolCall(ToolCall {
            signature: signature.take(),
            ..hosted(tool.string("id")?, name(kind), input)
        }));
        tool.skip(&["toolType"]);
        tool.finish(report);
    } else if hidden {
        out.body(ItemBody::Reasoning(Thought {
            text: body.filter(|text| !text.is_empty()).into_iter().collect(),
            encrypted: signature.take(),
            ..thought()
        }));
    } else {
        let content = if let Some(body) = body {
            visible = true;
            Some(Content::Text(body))
        } else if let Some(mut code) = fields.object("executableCode", "parts.executableCode")? {
            let language = code.text("language")?;
            code.skip(&["id"]);
            Some(Content::ExecutableCode {
                language: match language.as_str() {
                    "" | "LANGUAGE_UNSPECIFIED" => "python".into(),
                    _ => language.to_ascii_lowercase(),
                },
                code: code.text("code")?,
            })
        } else if let Some(mut result) =
            fields.object("codeExecutionResult", "parts.codeExecutionResult")?
        {
            result.skip(&["id"]);
            Some(Content::CodeResult {
                outcome: match result.text("outcome")?.as_str() {
                    "OUTCOME_OK" => "ok",
                    "OUTCOME_DEADLINE_EXCEEDED" => "deadline_exceeded",
                    _ => "failed",
                }
                .into(),
                output: result.text("output")?,
            })
        } else {
            decode_media(&mut fields)?.map(|media| Content::Media(Box::new(media)))
        };
        // A part can hold nothing but a signature.
        let content = content.or_else(|| signature.is_some().then(|| Content::Text(String::new())));
        let empty = matches!(&content, Some(Content::Text(text)) if text.is_empty());
        if let Some(content) = content.filter(|_| !empty || signature.is_some()) {
            visible &= !empty;
            out.part(Part {
                signature: signature.take(),
                ..part(content)
            });
        } else {
            visible = false;
        }
    }
    fields.lost(
        &["toolResponse", "functionResponse"],
        "hosted tool output without an equivalent",
        report,
    );
    fields.lost(
        &[
            "partMetadata",
            "mediaProcessing",
            "mediaResolution",
            "videoMetadata",
            "imageMetadata",
            "audioTranscription",
            "speechMetadata",
            "documentMetadata",
            "spreadsheetMetadata",
            "audioMetadata",
        ],
        "Gemini-only media information",
        report,
    );
    fields.finish(report);
    Ok(visible)
}

fn decode_media(fields: &mut Fields) -> Result<Option<Attachment>> {
    if let Some(mut blob) = fields.object("inlineData", "parts.inlineData")? {
        let mime = blob.string("mimeType")?;
        let data = media::inline(mime, &blob.need("data")?, "parts.inlineData.data")?;
        let mut out = media::attachment(data);
        out.filename = blob.string("displayName")?;
        return Ok(Some(out));
    }
    let Some(mut file) = fields.object("fileData", "parts.fileData")? else {
        return Ok(None);
    };
    let uri = file.need("fileUri")?;
    // Google storage locations are references of this provider, not public URLs.
    let native =
        uri.starts_with("gs://") || uri.starts_with("https://generativelanguage.googleapis.com/");
    let mut out = media::attachment(Media {
        content_type: file.string("mimeType")?,
        source: match native {
            true => Source::FileId(uri),
            false => Source::Uri(uri),
        },
    });
    out.filename = file.string("displayName")?;
    Ok(Some(out))
}

fn decode_safety(ratings: Vec<Value>) -> Result<Vec<SafetyRating>> {
    let ratings = ratings.into_iter().map(|rating| {
        let mut rating = Fields::new(rating, "safetyRatings")?;
        Ok(SafetyRating {
            category: rating.text("category")?,
            probability: rating.string("probability")?,
            severity: rating.string("severity")?,
            blocked: rating.flag("blocked"),
        })
    });
    ratings.collect()
}

fn decode_logprobs(mut result: Fields) -> Result<Vec<Logprob>> {
    let token = |value: Value| -> Result<Token> {
        let mut token = Fields::new(value, "logprobsResult")?;
        Ok(Token {
            text: token.text("token")?,
            bytes: None,
            // Protobuf JSON leaves out zero, which is a certain token.
            logprob: token
                .take("logProbability")
                .and_then(|logprob| logprob.as_f64())
                .unwrap_or_default(),
        })
    };
    let mut top = result.list("topCandidates")?.into_iter();
    let mut out = Vec::new();
    for chosen in result.list("chosenCandidates")? {
        let mut alternatives = Vec::new();
        if let Some(top) = top.next() {
            let mut top = Fields::new(top, "logprobsResult.topCandidates")?;
            for value in top.list("candidates")? {
                alternatives.push(token(value)?);
            }
        }
        out.push(Logprob {
            token: token(chosen)?,
            alternatives,
        });
    }
    Ok(out)
}

/// Positions are UTF-8 bytes. An empty range only says that the source was used.
fn span(start: u64, end: u64) -> Option<Span> {
    (start < end).then_some(Span {
        start,
        end,
        unit: Unit::Utf8Byte,
    })
}

fn decode_grounding(
    mut grounding: Fields,
    candidate: &mut Candidate,
    texts: &[usize],
    report: &mut Report,
) -> Result<()> {
    let mut chunks = Vec::new();
    for chunk in grounding.list("groundingChunks")? {
        let mut chunk = Fields::new(chunk, "groundingChunks")?;
        chunks.push(decode_chunk(&mut chunk)?);
    }
    for support in grounding.list("groundingSupports")? {
        let mut support = Fields::new(support, "groundingSupports")?;
        let (mut target, mut quoted, mut place) = (None, None, 0);
        if let Some(mut segment) = support.object("segment", "groundingSupports.segment")? {
            let start = segment.count("startIndex")?.unwrap_or_default();
            let end = segment.count("endIndex")?.unwrap_or_default();
            target = span(start, end);
            quoted = segment.string("text")?;
            place = segment.index("partIndex")?.unwrap_or_default();
        }
        for index in support.list("groundingChunkIndices")? {
            let index = index.as_u64().and_then(|index| usize::try_from(index).ok());
            let Some(Some((source, _))) = index.and_then(|index| chunks.get(index)) else {
                continue;
            };
            let citation = Citation {
                target: target.as_ref().map(|t| Span {
                    start: t.start,
                    end: t.end,
                    unit: Unit::Utf8Byte,
                }),
                source: copy(source),
                quoted_text: None,
            };
            cite(candidate, citation, quoted.as_deref(), place, texts);
            if let Some((_, used)) = index.and_then(|i| chunks.get_mut(i)?.as_mut()) {
                *used = true;
            }
        }
    }
    for (source, used) in chunks.into_iter().flatten() {
        if !used {
            candidate.grounding.push(Citation {
                target: None,
                source,
                quoted_text: None,
            });
        }
    }
    grounding.lost(
        &["webSearchQueries", "imageSearchQueries", "searchEntryPoint"],
        "search details besides the cited sources",
        report,
    );
    grounding.ignored(
        &["retrievalMetadata", "googleMapsWidgetContextToken"],
        "only of use to Google clients",
        report,
    );
    grounding.finish(report);
    Ok(())
}

/// The source, and whether a citation used it.
fn decode_chunk(chunk: &mut Fields) -> Result<Option<(CitationSource, bool)>> {
    for (key, address) in [
        ("web", "uri"),
        ("maps", "uri"),
        ("image", "sourceUri"),
        ("retrievedContext", "uri"),
    ] {
        let Some(mut source) = chunk.object(key, "groundingChunks.source")? else {
            continue;
        };
        let title = source.string("title")?;
        let uri = source.string(address)?;
        let file = source
            .string("mediaId")?
            .or(source.string("fileSearchStore")?);
        let source = match (uri, file) {
            (Some(url), _) => CitationSource::Url { url, title },
            (None, Some(id)) => CitationSource::File {
                id,
                filename: title,
                container: None,
            },
            (None, None) => return Ok(None),
        };
        return Ok(Some((source, false)));
    }
    Ok(None)
}

fn copy(source: &CitationSource) -> CitationSource {
    match source {
        CitationSource::Url { url, title } => CitationSource::Url {
            url: url.clone(),
            title: title.clone(),
        },
        CitationSource::File {
            id,
            filename,
            container,
        } => CitationSource::File {
            id: id.clone(),
            filename: filename.clone(),
            container: container.clone(),
        },
        CitationSource::Document { index, title, .. } => CitationSource::Document {
            index: *index,
            title: title.clone(),
            span: Span {
                start: 0,
                end: 0,
                unit: Unit::Block,
            },
        },
        CitationSource::SearchResult { index, source, .. } => CitationSource::SearchResult {
            index: *index,
            source: source.clone(),
            span: None,
        },
    }
}

/// Attach a citation to the text it refers to. Models count parts differently when
/// thoughts come first, so the quoted text decides. Without any text in this fragment
/// the citation stays on the candidate.
fn cite(
    candidate: &mut Candidate,
    mut citation: Citation,
    quoted: Option<&str>,
    place: usize,
    texts: &[usize],
) {
    let Some(target) = &citation.target else {
        candidate.grounding.push(citation);
        return;
    };
    let fits = |body: &str| {
        let slice = byte_range(target, body).and_then(|(start, end)| body.get(start..end));
        slice.is_some_and(|slice| quoted.is_none_or(|text| text == slice))
    };
    let named = texts.iter().position(|at| *at == place);
    let mut parts: Vec<&mut Part> = candidate.items.iter_mut().flat_map(text_parts).collect();
    let at = named
        .filter(|at| parts.get(*at).is_some_and(|part| fits(body(part))))
        .or_else(|| parts.iter().position(|part| fits(body(part))));
    match at {
        Some(at) => {
            let part = parts.swap_remove(at);
            let range = character_range(target, body(part));
            citation.target = range.map(|(start, end)| Span {
                start,
                end,
                unit: Unit::Character,
            });
            part.citations.push(citation);
        }
        // The position belongs to text that is not here.
        None => {
            if !parts.is_empty() {
                citation.target = None;
            }
            candidate.grounding.push(citation);
        }
    }
}

fn text_parts(item: &mut Item) -> impl Iterator<Item = &mut Part> {
    let parts = match &mut item.body {
        ItemBody::Message(message) => message.content.as_mut_slice(),
        _ => &mut [],
    };
    parts.iter_mut().filter(|part| !body(part).is_empty())
}

fn body(part: &Part) -> &str {
    match &part.body {
        Content::Text(text) => text,
        _ => "",
    }
}
