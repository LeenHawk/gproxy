use super::Part;
use crate::Vendor;
use bytes::Bytes;

#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub kind: MediaKind,
    pub source: MediaSource,
    pub mime: Option<String>,
    pub name: Option<String>,
    pub detail: Option<MediaDetail>,
    pub transcript: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Document,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MediaSource {
    Inline(Bytes),
    Url(String),
    File(FileRef),
    Text(String),
    Parts(Vec<Part>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRef {
    pub issuer: Vendor,
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaDetail {
    Auto,
    Low,
    Medium,
    High,
    Original,
}
