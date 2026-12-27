//! Generated media. Responses carry it inline as standard base64 or as a reference.
use super::{Result, error};
use bytes::Bytes;
use gyrcora_ir::{
    generation::Attachment,
    media::{Media, Source},
};

use crate::generation::base64::decode;
pub(crate) use crate::generation::base64::encode as base64;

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

pub(crate) fn inline(mime: Option<String>, data: &str, at: &str) -> Result<Media> {
    let data = decode(data).ok_or_else(|| error(at, "invalid base64 data"))?;
    Ok(Media {
        content_type: mime,
        source: Source::Inline(data.into()),
    })
}

/// Accepts remote and base64 data URLs.
pub(crate) fn url(url: String, at: &str) -> Result<Media> {
    let data = url.strip_prefix("data:").and_then(|rest| {
        let (header, data) = rest.split_once(',')?;
        Some((header.strip_suffix(";base64")?, data))
    });
    match data {
        Some((mime, data)) => inline(Some(mime.to_owned()), data, at),
        None => Ok(Media {
            content_type: None,
            source: Source::Uri(url),
        }),
    }
}

pub(crate) fn is(media: &Media, family: &str) -> bool {
    let mime = media.content_type.as_deref().unwrap_or_default();
    mime.split('/').next() == Some(family)
}

/// The bytes of media that arrived within the response.
pub(crate) fn bytes(media: &Media) -> Option<&Bytes> {
    match &media.source {
        Source::Inline(data) => Some(data),
        _ => None,
    }
}
