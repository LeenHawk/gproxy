//! Media sources shared by the four request formats.
use super::{Result, base64, fields::Path};
use bytes::Bytes;
use gyrcora_ir::{
    generation::Attachment,
    media::{Media, Source},
};

/// The part said what kind of media it is, but not its exact type.
pub(crate) const ANY_IMAGE: &str = "image/*";
pub(crate) const ANY_AUDIO: &str = "audio/*";
pub(crate) const ANY_VIDEO: &str = "video/*";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Image,
    Audio,
    Video,
    Document,
}

pub(crate) fn kind(media: &Media) -> Kind {
    let mime = media.content_type.as_deref().unwrap_or_default();
    match mime.split('/').next() {
        Some("image") => Kind::Image,
        Some("audio") => Kind::Audio,
        Some("video") => Kind::Video,
        _ => Kind::Document,
    }
}

/// Accepts remote and data URLs. A data URL's own type wins over the fallback.
pub(crate) fn from_url(url: String, fallback: Option<&str>, at: &Path<'_>) -> Result<Media> {
    let Some(rest) = url.strip_prefix("data:") else {
        return Ok(Media {
            content_type: fallback.map(Into::into),
            source: Source::Uri(url),
        });
    };
    let (header, data) = rest
        .split_once(',')
        .and_then(|(header, data)| Some((header.strip_suffix(";base64")?, data)))
        .ok_or_else(|| at.error("only base64 data URLs are supported"))?;
    let mime = Some(header).filter(|mime| !mime.is_empty()).or(fallback);
    from_base64(mime.map(Into::into), data, at)
}

pub(crate) fn from_base64(mime: Option<String>, data: &str, at: &Path<'_>) -> Result<Media> {
    let data = base64::decode(data).ok_or_else(|| at.error("invalid base64 data"))?;
    Ok(Media {
        content_type: mime,
        source: Source::Inline(data.into()),
    })
}

pub(crate) fn file_id(id: String, mime: Option<&str>) -> Media {
    Media {
        content_type: mime.map(Into::into),
        source: Source::FileId(id),
    }
}

pub(crate) fn attachment(media: Media) -> Attachment {
    Attachment {
        media,
        filename: None,
        title: None,
        detail: None,
        resolution: None,
        transcript: None,
        video: None,
    }
}

/// File formats without a declared type are identified by the file name.
pub(crate) fn type_of_name(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// OpenAI requires a file name next to inline file data.
pub(crate) fn default_name(mime: &str) -> &'static str {
    match essence(mime) {
        "application/pdf" => "document.pdf",
        "text/markdown" => "document.md",
        "text/csv" => "document.csv",
        "text/html" => "document.html",
        "application/json" => "document.json",
        _ => "document.txt",
    }
}

/// The type without parameters such as `charset`.
pub(crate) fn essence(mime: &str) -> &str {
    mime.split(';').next().unwrap_or(mime).trim()
}

/// What a target part can carry. File IDs must already belong to the target;
/// the resource layer resolves them before the request is encoded.
pub(crate) enum Form {
    Inline { mime: String, data: Bytes },
    Uri { uri: String, mime: Option<String> },
    File { id: String, mime: Option<String> },
}

pub(crate) fn form(media: Media, field: &str) -> Result<Form> {
    let mime = media.content_type.filter(|mime| !mime.ends_with("/*"));
    match media.source {
        Source::Inline(data) => {
            let mime = mime
                .or_else(|| sniff(&data).map(Into::into))
                .ok_or_else(|| crate::generation::error(field, "media type is unknown"))?;
            Ok(Form::Inline { mime, data })
        }
        Source::Uri(uri) => Ok(Form::Uri { uri, mime }),
        Source::FileId(id) => Ok(Form::File { id, mime }),
        Source::Stream(_) | Source::Managed(_) => Err(crate::generation::error(
            field,
            "media must be resolved for the target before encoding",
        )),
    }
}

pub(crate) fn data_url(mime: &str, data: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::encode(data))
}

fn sniff(data: &[u8]) -> Option<&'static str> {
    Some(match data {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'A',
            b'V',
            b'E',
            ..,
        ] => "audio/wav",
        [b'I', b'D', b'3', ..] => "audio/mpeg",
        [b'%', b'P', b'D', b'F', ..] => "application/pdf",
        _ => return None,
    })
}
