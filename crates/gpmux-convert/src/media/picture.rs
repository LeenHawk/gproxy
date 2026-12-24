//! Images that a request carries itself.
use super::{Result, form::Part};
use crate::family::error;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;

pub(super) struct Picture {
    pub mime: String,
    pub data: Bytes,
}

impl Picture {
    /// Clients often declare uploads as `application/octet-stream`, so the
    /// content decides if it is recognized.
    pub fn new(data: Bytes, declared: Option<&str>) -> Result<Self> {
        let declared = declared.filter(|mime| mime.starts_with("image/"));
        let mime = sniff(&data)
            .or(declared)
            .ok_or_else(|| error("image", "unknown image format"))?
            .to_owned();
        Ok(Self { mime, data })
    }

    pub fn from_part(part: &Part) -> Result<Self> {
        Self::new(part.data.clone(), part.mime.as_deref())
    }

    /// None for a URL that is not a data URL.
    pub fn from_url(url: &str) -> Option<Result<Self>> {
        let rest = url.strip_prefix("data:")?;
        Some(
            rest.split_once(";base64,")
                .and_then(|(mime, data)| Some((mime, STANDARD.decode(data).ok()?)))
                .ok_or_else(|| error("image", "expected a base64 data URL"))
                .and_then(|(mime, data)| Self::new(data.into(), Some(mime))),
        )
    }

    pub fn base64(&self) -> String {
        STANDARD.encode(&self.data)
    }
}

fn sniff(data: &[u8]) -> Option<&'static str> {
    Some(match data {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        _ if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") => "image/webp",
        _ => return None,
    })
}

/// Width and height of a PNG or JPEG, the formats that Gemini generates.
pub(super) fn dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if sniff(data)? == "image/png" {
        let side = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
        return Some((side(16)?, side(20)?));
    }
    let short = |at: usize| Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let mut at = 2;
    loop {
        // Every segment before the frame header states its length.
        let [0xff, marker] = *data.get(at..at + 2)? else {
            return None;
        };
        match marker {
            0xff => at += 1,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Some((short(at + 7)?.into(), short(at + 5)?.into()));
            }
            0xda => return None,
            _ => at += 2 + usize::from(short(at + 2)?),
        }
    }
}
