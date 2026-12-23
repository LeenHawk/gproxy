use crate::Direction;
use bytes::Bytes;

/// How to read the captured bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    /// Also used for unknown content. Anything but valid JSON is withheld.
    Json,
    JsonLines,
    Sse,
    WebSocket,
    Multipart {
        boundary: String,
    },
    Text,
    Media {
        mime: Option<String>,
    },
}

impl Format {
    pub fn from_content_type(value: Option<&str>) -> Self {
        let value = value.unwrap_or_default();
        let (mime, parameters) = value.split_once(';').unwrap_or((value, ""));
        let mime = mime.trim().to_ascii_lowercase();
        match mime.split_once('/').unwrap_or_default() {
            ("text", "event-stream") => Self::Sse,
            ("text", _) => Self::Text,
            ("multipart", _) => {
                let boundary = parameters.split(';').find_map(|parameter| {
                    let (name, value) = parameter.trim().split_once('=')?;
                    name.eq_ignore_ascii_case("boundary")
                        .then(|| value.trim_matches('"').to_owned())
                });
                boundary.map_or(Self::Json, |boundary| Self::Multipart { boundary })
            }
            ("image" | "audio" | "video", _) | ("application", "pdf" | "octet-stream") => {
                Self::Media { mime: Some(mime) }
            }
            ("application", "jsonl" | "jsonlines" | "ndjson" | "x-ndjson") => Self::JsonLines,
            _ => Self::Json,
        }
    }
}

/// One direction of an exchange, or of one turn on a connection.
///
/// Collecting only clones `Bytes` and never parses, so it can run while
/// forwarding. Bodies must have their content encoding already removed.
#[derive(Debug, Clone)]
pub struct BodyCapture {
    pub direction: Direction,
    pub turn: u64,
    pub format: Format,
    pub(crate) frames: Vec<Frame>,
    pub(crate) size: u64,
    pub(crate) partial: bool,
    held: usize,
    limit: usize,
}

#[derive(Debug, Clone)]
pub struct Frame {
    /// Position among the frames of both directions.
    pub sequence: u64,
    pub at_ms: i64,
    pub data: FrameData,
}

#[derive(Debug, Clone)]
pub enum FrameData {
    /// A piece of an HTTP body, or one WebSocket text message.
    Data(Bytes),
    Binary(Bytes),
    Close {
        code: u16,
        reason: String,
    },
}

impl BodyCapture {
    /// Keep at most `limit` bytes. Later frames are counted but dropped.
    pub fn new(direction: Direction, turn: u64, format: Format, limit: usize) -> Self {
        Self {
            direction,
            turn,
            format,
            frames: Vec::new(),
            size: 0,
            partial: false,
            held: 0,
            limit,
        }
    }

    pub fn push(&mut self, sequence: u64, at_ms: i64, data: FrameData) {
        let len = match &data {
            FrameData::Data(bytes) | FrameData::Binary(bytes) => bytes.len(),
            FrameData::Close { reason, .. } => reason.len(),
        };
        self.size += len as u64;
        // Tiny and empty messages also occupy space in the frame vector.
        if self.partial
            || len > self.limit - self.held
            || self.frames.len() > self.limit / size_of::<Frame>()
        {
            self.partial = true;
            return;
        }
        self.held += len;
        self.frames.push(Frame {
            sequence,
            at_ms,
            data,
        });
    }

    /// The transfer failed or was cancelled before the end.
    pub fn interrupt(&mut self) {
        self.partial = true;
    }
}

impl BodyCapture {
    /// Payload bytes and frame slots held until encoding.
    pub fn retained_bytes(&self) -> usize {
        self.held
            .saturating_add(self.frames.capacity().saturating_mul(size_of::<Frame>()))
    }

    /// Shed a queued payload while preserving how many bytes were observed.
    pub fn discard(&mut self) {
        self.frames = Vec::new();
        self.held = 0;
        self.partial = true;
    }
}
