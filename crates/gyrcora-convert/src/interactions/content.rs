//! Content blocks, and the citations next to generated text.
use super::Result;
use crate::Applied as Report;
use crate::generation::{
    base64, error,
    request::{
        controls::{json_bytes, lose, open_json, part},
        fields::{Fields, Path},
        history::output_parts,
        media::{self, ANY_AUDIO, ANY_IMAGE, ANY_VIDEO, Form, Kind},
    },
    response::{
        cite::{bytes, unquoted},
        items::is_link,
    },
};
use crate::media::files;
use gyrcora_ir::{
    generation::{
        Attachment, Citation, CitationSource, Content, Part, Span, ToolOutput, Unit, VideoClip,
    },
    media::{Media, Source},
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};
use std::time::Duration;

const RESOLUTION: &str = "MEDIA_RESOLUTION_";

/// The `type` of every content block. Steps have other names.
pub(super) fn is_content(value: &Value) -> bool {
    matches!(
        value["type"].as_str(),
        Some("text" | "image" | "audio" | "video" | "document")
    )
}

pub(super) fn decode(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Part> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let out = match kind.as_str() {
        "text" => {
            let mut out = part(Content::Text(fields.get("text")?.unwrap_or_default()));
            out.citations = annotations(fields.array("annotations")?, at, report)?;
            out
        }
        "image" => decode_media(&mut fields, Some(ANY_IMAGE), report)?,
        "audio" => decode_media(&mut fields, Some(ANY_AUDIO), report)?,
        "video" => decode_media(&mut fields, Some(ANY_VIDEO), report)?,
        "document" => decode_media(&mut fields, None, report)?,
        _ => return Err(at.key("type").error("unknown content type")),
    };
    fields.finish(report);
    Ok(out)
}

pub(super) fn decode_all(
    values: Vec<Value>,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<Part>> {
    let parts = values
        .into_iter()
        .enumerate()
        .map(|(index, value)| decode(value, &at.index(index), report));
    parts.collect()
}

fn is_stored(uri: &str) -> bool {
    uri.starts_with("gs://") || uri.starts_with("https://generativelanguage.googleapis.com/")
}

fn decode_media(
    fields: &mut Fields<'_>,
    fallback: Option<&str>,
    report: &mut Report,
) -> Result<Part> {
    let at = fields.at;
    let mime = audio_type(
        fields.get("mime_type")?,
        fields.get("sample_rate")?,
        fields.get("channels")?,
    );
    let mime = mime.or_else(|| fallback.map(str::to_owned));
    let data: Option<String> = fields.get("data")?;
    let uri: Option<String> = fields.get("uri")?;
    let media = match (data.filter(|data| !data.is_empty()), uri) {
        (Some(data), _) => media::from_base64(mime, &data, at)?,
        (None, Some(uri)) => {
            // Google storage locations are references of this provider, not public URLs.
            Media {
                content_type: mime,
                source: match is_stored(&uri) {
                    true => Source::FileId(crate::file_id(&uri).to_owned()),
                    false => Source::Uri(uri),
                },
            }
        }
        (None, None) => return Err(at.error("media needs either data or a uri")),
    };
    let mut out = media::attachment(media);
    out.resolution = fields
        .get::<String>("resolution")?
        .map(|level| format!("{RESOLUTION}{}", level.to_ascii_uppercase()));
    out.video = decode_processing(fields, report)?;
    for annotation in fields.array("annotations")? {
        // Without its role a mask would pass for an ordinary picture.
        if annotation["type"] == "image_metadata" && annotation.get("reference_type").is_some() {
            return Err(at
                .key("annotations")
                .error("other protocols have no base image or mask role"));
        }
        report.loss("content.annotations", "sources of an image are not carried");
    }
    fields.lost(
        &["content.metadata"],
        "Gemini-only media description",
        report,
    );
    Ok(part(Content::Media(Box::new(out))))
}

/// Raw samples can only be played with their rate, which others read from the type.
pub(super) fn audio_type(
    mime: Option<String>,
    rate: Option<u64>,
    channels: Option<u64>,
) -> Option<String> {
    let mut mime = mime?;
    if matches!(
        mime.to_ascii_lowercase().as_str(),
        "audio/l16" | "audio/alaw" | "audio/mulaw"
    ) {
        for (key, value) in [("rate", rate), ("channels", channels)] {
            if let Some(value) = value {
                mime.push_str(&format!(";{key}={value}"));
            }
        }
    }
    Some(mime)
}

/// A selected range changes what the model sees, so it is never dropped quietly.
fn decode_processing(fields: &mut Fields<'_>, report: &mut Report) -> Result<Option<VideoClip>> {
    let at = fields.at.key("processing");
    let options = match fields.take("processing") {
        None => return Ok(None),
        Some(Value::String(mode)) => {
            lose(
                mode == "agentic",
                "content.processing",
                "the target cannot explore media with tools of its own",
                report,
            );
            return Ok(None);
        }
        Some(options) => options,
    };
    let mut options = Fields::new(options, &at)?;
    for key in ["page_options", "spreadsheet_options"] {
        if options.has(key) {
            return Err(at
                .key(key)
                .error("other protocols cannot select a part of a document"));
        }
    }
    options.take("type");
    options.lost(
        &["content.processing.content_layers"],
        "Gemini-only media option",
        report,
    );
    let clip = VideoClip {
        start: seconds(options.get("start_offset")?, &at.key("start_offset"))?,
        end: seconds(options.get("end_offset")?, &at.key("end_offset"))?,
        frames_per_second: options.get("fps")?,
    };
    options.finish(report);
    let used = clip.start.is_some() || clip.end.is_some() || clip.frames_per_second.is_some();
    Ok(used.then_some(clip))
}

/// Protobuf durations are written as seconds, such as `1.5s`.
fn seconds(value: Option<String>, at: &Path<'_>) -> Result<Option<Duration>> {
    let Some(value) = value else {
        return Ok(None);
    };
    value
        .strip_suffix('s')
        .and_then(|number| number.parse().ok())
        .and_then(|number| Duration::try_from_secs_f64(number).ok())
        .map(Some)
        .ok_or_else(|| at.error("expected a duration such as 1.5s"))
}

/// Citations count bytes of the text they belong to.
pub(super) fn annotations(
    values: Vec<Value>,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<Citation>> {
    let at = at.key("annotations");
    let mut out = Vec::new();
    for (index, value) in values.into_iter().enumerate() {
        let at = at.index(index);
        let mut fields = Fields::new(value, &at)?;
        let kind: String = fields.required("type")?;
        let start: Option<u64> = fields.get("start_index")?;
        let end: Option<u64> = fields.get("end_index")?;
        // Protobuf JSON leaves out a start of zero.
        let target = end.map(|end| Span {
            start: start.unwrap_or_default(),
            end,
            unit: Unit::Utf8Byte,
        });
        let source = match kind.as_str() {
            "url_citation" => {
                fields.lost(
                    &["annotations.image_url"],
                    "only the page of a cited image is carried",
                    report,
                );
                CitationSource::Url {
                    url: fields.required("url")?,
                    title: fields.get("title")?,
                }
            }
            "place_citation" => {
                fields.lost(
                    &["annotations.review_snippets"],
                    "map reviews are not carried across protocols",
                    report,
                );
                let place: Option<String> = fields.get("place_id")?;
                let title = fields.get("name")?;
                match fields.get("url")?.or(place) {
                    Some(url) => CitationSource::Url { url, title },
                    None => {
                        report.loss("annotations", "a place without an address");
                        continue;
                    }
                }
            }
            "file_citation" => {
                fields.lost(
                    &["annotations.custom_metadata"],
                    "details of a source without an equivalent",
                    report,
                );
                let filename: Option<String> = fields.get("file_name")?;
                let media: Option<String> = fields.get("media_id")?;
                let mut id = fields.get("document_uri")?.or(media);
                if id.is_none() {
                    id = fields.get("source")?;
                }
                fields.lost(
                    &["annotations.source"],
                    "the client has one address of a source",
                    report,
                );
                let Some(id) = id.or_else(|| filename.clone()) else {
                    report.loss("annotations", "a source without a name or an address");
                    continue;
                };
                CitationSource::File {
                    id,
                    filename,
                    container: None,
                    page: fields.get("page_number")?,
                }
            }
            _ => {
                report.loss("annotations", "annotation without an equivalent");
                continue;
            }
        };
        fields.finish(report);
        out.push(Citation {
            target,
            source,
            quoted_text: None,
            replay: None,
        });
    }
    Ok(out)
}

/// Return nothing for content the caller has to place outside of a content list.
pub(super) fn encode(part: Part, report: &mut Report) -> Result<Option<Value>> {
    Ok(match part.body {
        Content::Text(text) => {
            let cited = cite(part.citations, &text, report);
            let mut out = json!({ "type": "text", "text": text });
            if !cited.is_empty() {
                out["annotations"] = cited.into();
            }
            Some(out)
        }
        Content::Refusal(text) => {
            report.loss("content.refusal", "the refusal reads as ordinary text");
            Some(json!({ "type": "text", "text": text }))
        }
        Content::Media(attachment) => Some(encode_media(*attachment, report)?),
        _ => None,
    })
}

fn encode_media(attachment: Attachment, report: &mut Report) -> Result<Value> {
    let Attachment {
        media,
        filename: _,
        title: _,
        detail,
        resolution,
        transcript,
        video,
    } = attachment;
    let kind = match media::kind(&media) {
        Kind::Image => "image",
        Kind::Audio => "audio",
        Kind::Video => "video",
        Kind::Document => "document",
    };
    let mut out = json!({ "type": kind });
    let mime = match media::form(media, "content.media")? {
        Form::Inline { mime, data } => {
            out["data"] = base64::encode(&data).into();
            Some(mime)
        }
        Form::Uri { uri, mime } => {
            out["uri"] = uri.into();
            mime
        }
        Form::File { id, mime } => {
            out["uri"] = match is_stored(&id) {
                true => id.into(),
                false => files::uri(crate::file_id(&id)).into(),
            };
            mime
        }
    };
    if let Some(mime) = mime {
        out["mime_type"] = media::essence(&mime).to_ascii_lowercase().into();
        for parameter in mime.split(';').skip(1) {
            let Some((name, number)) = parameter.trim().split_once('=') else {
                continue;
            };
            let key = match name {
                "rate" => "sample_rate",
                "channels" => "channels",
                _ => continue,
            };
            if let Ok(number) = number.parse::<u64>() {
                out[key] = number.into();
            }
        }
    }
    let native = resolution.and_then(|level| Some(level.strip_prefix(RESOLUTION)?.to_lowercase()));
    let level = native.or_else(|| match detail.as_deref() {
        Some(level @ ("low" | "high")) => Some(level.to_owned()),
        None | Some("auto") => None,
        Some(_) => {
            report.loss("content.detail", "the target has no such level of detail");
            None
        }
    });
    if let Some(level) = level.filter(|level| level != "unspecified") {
        out["resolution"] = level.into();
    }
    lose(
        transcript.is_some_and(|text| !text.is_empty()),
        "content.transcript",
        "the audio is sent without its transcript",
        report,
    );
    if let Some(clip) = video {
        let mut native = json!({ "type": "static" });
        for (key, offset) in [("start_offset", clip.start), ("end_offset", clip.end)] {
            if let Some(offset) = offset {
                native[key] = format!("{}s", offset.as_secs_f64()).into();
            }
        }
        if let Some(rate) = clip.frames_per_second {
            native["fps"] = rate.into();
        }
        out["processing"] = native;
    }
    Ok(out)
}

pub(super) fn cite(citations: Vec<Citation>, text: &str, report: &mut Report) -> Vec<Value> {
    let citations = citations.into_iter().map(|citation| {
        unquoted(&citation, report);
        let range = bytes(&citation, text);
        if range.is_none() && citation.target.is_some() {
            report.loss("annotations.position", "the cited text is not in this step");
        }
        let mut native = match citation.source {
            CitationSource::Url { url, title } => {
                json!({ "type": "url_citation", "url": url, "title": title })
            }
            CitationSource::SearchResult { source, title, .. } if is_link(&source) => {
                json!({ "type": "url_citation", "url": source, "title": title })
            }
            CitationSource::SearchResult { source, title, .. } => {
                json!({ "type": "file_citation", "document_uri": source, "file_name": title })
            }
            CitationSource::File {
                id, filename, page, ..
            } => json!({
                "type": "file_citation", "document_uri": id, "file_name": filename,
                "page_number": page,
            }),
            CitationSource::Document {
                title,
                file_id,
                span,
                ..
            } => {
                let mut native = json!({
                    "type": "file_citation", "document_uri": file_id, "file_name": title,
                });
                if matches!(span.unit, Unit::Page) {
                    native["page_number"] = span.start.into();
                } else {
                    report.loss(
                        "annotations.position",
                        "the place within the cited document is not carried",
                    );
                }
                native
            }
        };
        if let Some(fields) = native.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
        }
        if let Some((start, end)) = range {
            native["start_index"] = start.into();
            native["end_index"] = end.into();
        }
        native
    });
    citations.collect()
}

/// A tool's result is plain text, a list of content or any JSON.
pub(super) fn decode_result(
    value: Value,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<ToolOutput> {
    Ok(match value {
        Value::Null => ToolOutput::Text(String::new()),
        Value::String(text) => ToolOutput::Text(text),
        Value::Array(list) if !list.is_empty() && list.iter().all(is_content) => {
            ToolOutput::Parts(decode_all(list, at, report)?)
        }
        value => ToolOutput::Json(json_bytes(&value)),
    })
}

pub(super) fn encode_result(output: ToolOutput, report: &mut Report) -> Result<Value> {
    if let ToolOutput::Json(json) = &output {
        return Ok(match open_json(json, "function_result.result")? {
            object @ Value::Object(_) => object,
            value => value.to_string().into(),
        });
    }
    let mut content = Vec::new();
    for part in output_parts(output, Dialect::Gemini, report)? {
        let block = encode(part, report)?
            .ok_or_else(|| error("function_result.result", "content without an equivalent"))?;
        content.push(block);
    }
    // One text is the common case, and every model accepts it as a string.
    Ok(match content.as_mut_slice() {
        [] => "".into(),
        [only] if only["type"] == "text" => only["text"].take(),
        _ => content.into(),
    })
}
