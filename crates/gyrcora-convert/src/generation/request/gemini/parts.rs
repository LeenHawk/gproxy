//! Content parts in both directions.
use crate::generation::{
    Report, error,
    request::{
        Result, base64,
        controls::{json_bytes, lose, part, seal, unseal},
        fields::{Fields, Path},
        history::Turn,
        media::{self, Form},
        tools::tool_name,
    },
};
use gyrcora_ir::{
    generation::{
        Attachment, Content, Execution, Item, ItemBody, Part, Role, Thought, ToolCall, ToolInput,
        ToolOutput, ToolResult, VideoClip,
    },
    media::{Media, Source},
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};
use std::time::Duration;

/// `role` overrides the content's own role.
pub(super) fn decode_content(
    value: Value,
    role: Option<Role>,
    at: &Path<'_>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::camel(value, at)?;
    let own: Option<String> = fields.get("role")?;
    let role: fn() -> Role = match (role, own.as_deref()) {
        (Some(_), _) => || Role::System,
        (None, None | Some("user" | "function")) => || Role::User,
        (None, Some("model")) => || Role::Assistant,
        (None, Some(_)) => return Err(at.key("role").error("unknown content role")),
    };
    let mut turn = Turn::new(items, role, None);
    let parent = at.key("parts");
    let parts = match fields.take("parts") {
        None => Vec::new(),
        Some(Value::Array(parts)) => parts,
        // Protobuf JSON also accepts a single element for a repeated field.
        Some(part) => vec![part],
    };
    for (index, part) in parts.into_iter().enumerate() {
        decode_part(part, &parent.index(index), &mut turn, report)?;
    }
    turn.close();
    fields.finish(report);
    Ok(())
}

fn decode_part(
    value: Value,
    at: &Path<'_>,
    turn: &mut Turn<'_>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::camel(value, at)?;
    let mut signature = fields
        .get::<String>("thoughtSignature")?
        .filter(|signature| !signature.is_empty())
        .map(|signature| seal(Dialect::Gemini, signature));
    let thought = fields.get::<bool>("thought")? == Some(true);
    let text: Option<String> = fields.get("text")?;
    if let Some(call) = fields.take("functionCall") {
        let at = at.key("functionCall");
        let mut call = Fields::camel(call, &at)?;
        let args = call.take("args").unwrap_or_else(|| json!({}));
        if !args.is_object() {
            return Err(at.key("args").error("expected an object"));
        }
        turn.item(ItemBody::ToolCall(ToolCall {
            call_id: call.get("id")?,
            tool: tool_name(call.required("name")?),
            execution: Execution::Client,
            input: ToolInput::Object(json_bytes(&args)),
            signature: signature.take(),
        }));
        call.finish(report);
    } else if let Some(response) = fields.take("functionResponse") {
        let mut result = decode_response(response, &at.key("functionResponse"), report)?;
        result.signature = signature.take();
        turn.item(ItemBody::ToolResult(result));
    } else if thought {
        turn.item(ItemBody::Reasoning(Thought {
            text: text.into_iter().collect(),
            summary: Vec::new(),
            encrypted: signature.take(),
            redacted: None,
        }));
    } else {
        let body = if let Some(text) = text {
            Some(Content::Text(text))
        } else if let Some(code) = fields.take("executableCode") {
            let at = at.key("executableCode");
            let mut code = Fields::camel(code, &at)?;
            let language: Option<String> = code.get("language")?;
            let body = Content::ExecutableCode {
                language: language
                    .unwrap_or_else(|| "python".into())
                    .to_ascii_lowercase(),
                code: code.required("code")?,
            };
            code.take("id");
            code.finish(report);
            Some(body)
        } else if let Some(result) = fields.take("codeExecutionResult") {
            let at = at.key("codeExecutionResult");
            let mut result = Fields::camel(result, &at)?;
            let outcome: Option<String> = result.get("outcome")?;
            let body = Content::CodeResult {
                outcome: match outcome.as_deref() {
                    Some("OUTCOME_OK") => "ok",
                    Some("OUTCOME_DEADLINE_EXCEEDED") => "deadline_exceeded",
                    _ => "failed",
                }
                .into(),
                output: result.get("output")?.unwrap_or_default(),
            };
            result.take("id");
            result.finish(report);
            Some(body)
        } else {
            decode_media(&mut fields, report)?
                .map(|attachment| Content::Media(Box::new(attachment)))
        };
        // A part can hold nothing but a signature.
        let body = body.or_else(|| signature.is_some().then(|| Content::Text(String::new())));
        if let Some(body) = body {
            let mut out = part(body);
            out.signature = signature.take();
            turn.part(out);
        }
    }
    fields.lost(
        &["contents.parts.toolCall", "contents.parts.toolResponse"],
        "hosted tool history cannot be replayed elsewhere",
        report,
    );
    fields.lost(
        &[
            "contents.parts.partMetadata",
            "contents.parts.mediaProcessing",
            "contents.parts.audioTranscription",
            "contents.parts.speechMetadata",
            "contents.parts.documentMetadata",
            "contents.parts.spreadsheetMetadata",
            "contents.parts.audioMetadata",
        ],
        "Gemini-only media option",
        report,
    );
    fields.finish(report);
    Ok(())
}

/// Reads inline and file data with the options next to them.
fn decode_media(fields: &mut Fields<'_>, report: &mut Report) -> Result<Option<Attachment>> {
    let at = fields.at;
    let mut out = if let Some(blob) = fields.take("inlineData") {
        let at = at.key("inlineData");
        let mut blob = Fields::camel(blob, &at)?;
        let mime = blob.get("mimeType")?;
        let data: String = blob.required("data")?;
        let mut out = media::attachment(media::from_base64(mime, &data, &at)?);
        out.filename = blob.get("displayName")?;
        blob.finish(report);
        out
    } else if let Some(file) = fields.take("fileData") {
        let at = at.key("fileData");
        let mut file = Fields::camel(file, &at)?;
        let mime: Option<String> = file.get("mimeType")?;
        let uri: String = file.required("fileUri")?;
        // Google storage locations are references of this provider, not public URLs.
        let native = uri.starts_with("gs://")
            || uri.starts_with("https://generativelanguage.googleapis.com/");
        let mut out = media::attachment(Media {
            content_type: mime,
            source: if native {
                Source::FileId(crate::file_id(&uri).to_owned())
            } else {
                Source::Uri(uri)
            },
        });
        out.filename = file.get("displayName")?;
        file.finish(report);
        out
    } else {
        return Ok(None);
    };
    if let Some(video) = fields.take("videoMetadata") {
        let at = at.key("videoMetadata");
        let mut video = Fields::camel(video, &at)?;
        out.video = Some(VideoClip {
            start: seconds(video.get("startOffset")?, &at.key("startOffset"))?,
            end: seconds(video.get("endOffset")?, &at.key("endOffset"))?,
            frames_per_second: video.get("fps")?,
        });
        video.lost(
            &["contents.parts.videoMetadata.contentLayers"],
            "Gemini-only media option",
            report,
        );
        video.finish(report);
    }
    if let Some(resolution) = fields.take("mediaResolution") {
        let at = at.key("mediaResolution");
        let mut resolution = Fields::camel(resolution, &at)?;
        out.resolution = resolution.get("level")?;
        resolution.finish(report);
    }
    if let Some(image) = fields.take("imageMetadata") {
        // Without its role a mask would pass for an ordinary picture.
        let at = at.key("imageMetadata");
        let mut image = Fields::camel(image, &at)?;
        let kind: Option<String> = image.get("referenceType")?;
        if matches!(kind.as_deref(), Some("BASE_IMAGE" | "MASK")) {
            return Err(at
                .key("referenceType")
                .error("other protocols have no base image or mask role"));
        }
        image.finish(report);
    }
    Ok(Some(out))
}

fn decode_response(value: Value, at: &Path<'_>, report: &mut Report) -> Result<ToolResult> {
    let mut fields = Fields::camel(value, at)?;
    if fields.get::<bool>("willContinue")? == Some(true) {
        return Err(at
            .key("willContinue")
            .error("target cannot keep a tool call open for a later result"));
    }
    fields.lost(
        &["contents.parts.functionResponse.scheduling"],
        "target has no asynchronous results",
        report,
    );
    let mut response = match fields.take("response") {
        None => Default::default(),
        Some(Value::Object(response)) => response,
        Some(_) => return Err(at.key("response").error("expected an object")),
    };
    // Gemini documents these two keys as the output and the error of a function.
    let single = response.len() == 1;
    let is_error = single && response.contains_key("error");
    let output = match response.remove("error").filter(|_| is_error) {
        Some(error) => plain(error),
        None if single && response.contains_key("output") => {
            plain(response.remove("output").unwrap_or_default())
        }
        None => ToolOutput::Json(json_bytes(&Value::Object(response))),
    };
    let mut media = Vec::new();
    let parent = at.key("parts");
    for (index, value) in fields.array("parts")?.into_iter().enumerate() {
        let at = parent.index(index);
        let mut fields = Fields::camel(value, &at)?;
        if let Some(attachment) = decode_media(&mut fields, report)? {
            media.push(part(Content::Media(Box::new(attachment))));
        }
        fields.finish(report);
    }
    let output = if media.is_empty() {
        output
    } else {
        let mut parts =
            crate::generation::request::history::output_parts(output, Dialect::Gemini, report)?;
        parts.extend(media);
        ToolOutput::Parts(parts)
    };
    let out = ToolResult {
        call_id: fields.get("id")?,
        tool: Some(tool_name(fields.required("name")?)),
        is_error: is_error.then_some(true),
        output,
        signature: None,
    };
    fields.finish(report);
    Ok(out)
}

fn plain(value: Value) -> ToolOutput {
    match value {
        Value::String(text) => ToolOutput::Text(text),
        value => ToolOutput::Json(json_bytes(&value)),
    }
}

/// Protobuf durations are written as seconds, such as `1.5s`.
fn seconds(value: Option<String>, at: &Path<'_>) -> Result<Option<Duration>> {
    value
        .map(|value| {
            value
                .strip_suffix('s')
                .and_then(|number| number.parse().ok())
                .and_then(|number| Duration::try_from_secs_f64(number).ok())
                .ok_or_else(|| at.error("expected a duration such as 1.5s"))
        })
        .transpose()
}

pub(super) fn encode_parts(parts: Vec<Part>, report: &mut Report) -> Result<Vec<Value>> {
    let mut out = Vec::with_capacity(parts.len());
    let mut skipped = false;
    for part in parts {
        let mut value = match part.body {
            Content::Text(text) => json!({ "text": text }),
            Content::Media(attachment) => encode_media(*attachment, report)?,
            Content::ExecutableCode { language, code } => {
                skipped = language != "python";
                if skipped {
                    report.loss("items.code_execution", "target replays only Python code");
                    continue;
                }
                json!({ "executableCode": { "language": "PYTHON", "code": code } })
            }
            Content::CodeResult { .. } if skipped => continue,
            Content::CodeResult { outcome, output } => {
                let outcome = match outcome.as_str() {
                    "ok" => "OUTCOME_OK",
                    "deadline_exceeded" => "OUTCOME_DEADLINE_EXCEEDED",
                    _ => "OUTCOME_FAILED",
                };
                json!({ "codeExecutionResult": { "outcome": outcome, "output": output } })
            }
            _ => {
                return Err(error(
                    "items.content",
                    "target has no part for this content",
                ));
            }
        };
        if let Some(signature) = unseal(part.signature, Dialect::Gemini) {
            value["thoughtSignature"] = signature.into();
        }
        out.push(value);
    }
    Ok(out)
}

fn encode_media(attachment: Attachment, report: &mut Report) -> Result<Value> {
    let Attachment {
        media,
        filename: _,
        title: _,
        detail,
        resolution,
        transcript: _,
        video,
    } = attachment;
    lose(
        detail.is_some_and(|detail| detail != "auto"),
        "items.media.detail",
        "target has no image detail level",
        report,
    );
    let file_data = |uri: String, mime: Option<String>| {
        let mut file = json!({"fileUri":uri});
        if let Some(mime) = mime {
            file["mimeType"] = mime.into();
        }
        json!({"fileData":file})
    };
    let mut out = match media::form(media, "items.media")? {
        Form::Inline { mime, data } => {
            json!({ "inlineData": { "mimeType": mime, "data": base64::encode(&data) } })
        }
        Form::Uri { uri, mime } => file_data(uri, mime),
        Form::File { id, mime } => {
            let uri = if id.starts_with("gs://")
                || id.starts_with("https://generativelanguage.googleapis.com/")
            {
                id
            } else {
                crate::media::files::uri(crate::file_id(&id))
            };
            file_data(uri, mime)
        }
    };
    if let Some(VideoClip {
        start,
        end,
        frames_per_second,
    }) = video
    {
        let mut clip = json!({});
        for (key, offset) in [("startOffset", start), ("endOffset", end)] {
            if let Some(offset) = offset {
                clip[key] = format!("{}s", offset.as_secs_f64()).into();
            }
        }
        if let Some(rate) = frames_per_second {
            clip["fps"] = rate.into();
        }
        out["videoMetadata"] = clip;
    }
    if let Some(level) = resolution {
        out["mediaResolution"] = json!({ "level": level });
    }
    Ok(out)
}
