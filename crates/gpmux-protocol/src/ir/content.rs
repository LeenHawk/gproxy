use crate::Dialect;
use bytes::Bytes;

/// Codecs neither merge nor split messages when decoding. A target that needs
/// strict alternation merges neighbours when encoding.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

/// Tool results are parts of a `User` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    Developer,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub kind: PartKind,
    /// Vendor proof attached to this part. Gemini signs text and tool calls as
    /// well as reasoning, so it is not a field of `Reasoning`.
    pub signature: Option<Signature>,
    /// The client asked for a cache breakpoint after this part.
    pub cache: Option<CacheHint>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartKind {
    Text {
        text: String,
        citations: Vec<Citation>,
    },
    Refusal(String),
    Media(Media),
    Reasoning(Reasoning),
    ToolCall(ToolCall),
    ToolResult(ToolResult),
}

/// Only valid for the vendor that issued it; encoders for any other drop it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub issuer: Dialect,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheHint {
    Default,
    FiveMinutes,
    OneHour,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reasoning {
    pub text: String,
    /// `text` is the vendor's summary rather than the reasoning itself.
    pub summary: bool,
    /// The vendor withheld the text and only the signature carries it.
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub kind: MediaKind,
    pub mime: Option<String>,
    pub name: Option<String>,
    pub source: MediaSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Document,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaSource {
    Inline(Bytes),
    Url(String),
    /// An uploaded file; its id means nothing outside `issuer`.
    File {
        issuer: Dialect,
        id: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// Gemini may omit ids; its decoder then derives one from the position.
    pub id: String,
    pub name: String,
    pub input: ToolInput,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolInput {
    /// JSON text exactly as the model wrote it. It may not parse.
    Json(String),
    /// Free text for a `ToolKind::Text` tool, such as Codex's `apply_patch`.
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub call_id: String,
    /// Text and media only.
    pub parts: Vec<Part>,
    pub is_error: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub url: Option<String>,
    pub title: Option<String>,
    pub quote: Option<String>,
}
