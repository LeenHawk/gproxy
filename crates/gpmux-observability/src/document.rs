//! The manifest of a body and its reconstructed form. Positions are kept in a
//! typed list next to the JSON, so no key in user content has special meaning.
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::Value;
use std::{collections::BTreeSet, fmt};

/// A keyed BLAKE3 digest. The key is derived from the [`Scope`](crate::Scope).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(type = "string"))]
pub struct BlobId(pub [u8; 32]);

impl BlobId {
    pub fn parse(hex: &str) -> Option<Self> {
        let mut id = [0; 32];
        if hex.len() != 64 || !hex.is_ascii() {
            return None;
        }
        for (index, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(Self(id))
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for BlobId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for BlobId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hex = String::deserialize(deserializer)?;
        Self::parse(&hex).ok_or_else(|| D::Error::custom("invalid blob ID"))
    }
}

/// The root of one stored body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Document {
    Single(Payload),
    Events {
        lanes: Vec<Lane>,
        events: Vec<Event>,
    },
    Multipart(Vec<Part>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Payload {
    Json(Template),
    Text(Text),
    Media(Media),
    /// A WebSocket close frame.
    Close {
        code: u16,
        reason: String,
    },
    Withheld {
        size: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    pub sequence: u64,
    pub at_ms: i64,
    /// The SSE event name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub data: Payload,
}

/// Deltas of one output, joined. Events consume it in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Text(Text),
    Media(Media),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub file_name: Option<String>,
    pub data: Payload,
}

/// JSON with null at every extracted position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub meta: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<Ref>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ref {
    pub path: Vec<Step>,
    pub value: Extracted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PathStep"))]
pub enum Step {
    Index(usize),
    Key(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Extracted {
    Text(Text),
    Media(Media),
    /// One stored [`Template`].
    Item(BlobId),
    /// An array. Each page lists the IDs of consecutive items.
    Items(Vec<BlobId>),
    /// The next `len` bytes of a lane.
    Slice {
        lane: usize,
        len: usize,
    },
}

/// Consecutive chunks of UTF-8 text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text(pub Vec<BlobId>);

/// Decoded bytes, and how the string in the JSON was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Media {
    pub id: BlobId,
    pub size: u64,
    pub mime: Option<String>,
    pub encoding: MediaEncoding,
    /// The start of a data URL, up to and including the comma.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum MediaEncoding {
    Binary,
    Base64,
    Base64NoPad,
    Base64Url,
    Base64UrlNoPad,
}

impl Document {
    /// The blobs this document refers to directly.
    pub fn children(&self) -> BTreeSet<BlobId> {
        let mut ids = BTreeSet::new();
        match self {
            Self::Single(payload) => payload.collect(&mut ids),
            Self::Events { lanes, events } => {
                for lane in lanes {
                    match lane {
                        Lane::Text(text) => ids.extend(&text.0),
                        Lane::Media(media) => ids.extend([media.id]),
                    }
                }
                for event in events {
                    event.data.collect(&mut ids);
                }
            }
            Self::Multipart(parts) => {
                for part in parts {
                    part.data.collect(&mut ids);
                }
            }
        }
        ids
    }
}

impl Payload {
    fn collect(&self, ids: &mut BTreeSet<BlobId>) {
        match self {
            Self::Json(template) => ids.extend(template.children()),
            Self::Text(text) => ids.extend(&text.0),
            Self::Media(media) => ids.extend([media.id]),
            Self::Close { .. } | Self::Withheld { .. } => {}
        }
    }
}

impl Template {
    pub fn children(&self) -> BTreeSet<BlobId> {
        let mut ids = BTreeSet::new();
        for reference in &self.refs {
            match &reference.value {
                Extracted::Text(Text(chunks)) => ids.extend(chunks),
                Extracted::Items(pages) => ids.extend(pages),
                Extracted::Item(id) => ids.extend([*id]),
                Extracted::Media(media) => ids.extend([media.id]),
                Extracted::Slice { .. } => {}
            }
        }
        ids
    }
}

/// A reconstructed body. JSON is equivalent to the redacted original, but key
/// order and whitespace are not kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LogBody"))]
pub struct Body {
    pub content: Content,
    /// Every media item. Its position in the JSON is null unless the bytes
    /// were supplied for decoding.
    pub media: Vec<MediaAt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "BodyContent"))]
pub enum Content {
    Single(Decoded),
    Events(Vec<DecodedEvent>),
    Multipart(Vec<DecodedPart>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Decoded {
    Json(Value),
    Text(String),
    /// See [`Body::media`].
    Media,
    Close {
        code: u16,
        reason: String,
    },
    Withheld {
        size: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct DecodedEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    pub sequence: u64,
    pub at_ms: i64,
    pub name: Option<String>,
    pub data: Decoded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct DecodedPart {
    pub name: String,
    pub file_name: Option<String>,
    pub data: Decoded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MediaAt {
    /// Index of the event or multipart part, otherwise zero.
    pub entry: usize,
    pub path: Vec<Step>,
    pub media: Media,
}
