use crate::Direction;
use bytes::Bytes;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

/// Shared across live exchanges and the writer queue. No blocking or waiting
/// for capacity on a sender. Dropping a segment frees its reservation.
#[derive(Debug, Clone)]
pub struct CaptureBudget {
    used: Arc<AtomicUsize>,
    limit: usize,
}

impl CaptureBudget {
    pub fn new(limit: usize) -> Self {
        Self {
            used: Arc::default(),
            limit,
        }
    }
    pub fn used(&self) -> usize {
        self.used.load(Relaxed)
    }
    fn acquire(&self, n: usize) -> bool {
        self.used
            .try_update(Relaxed, Relaxed, |used| {
                (n <= self.limit - used).then(|| used + n)
            })
            .is_ok()
    }
}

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
#[derive(Debug)]
pub struct BodyCapture {
    pub direction: Direction,
    pub turn: u64,
    pub format: Format,
    pub(crate) frames: Vec<Frame>,
    pub(crate) size: u64,
    pub(crate) partial: bool,
    pub(crate) segment: u64,
    budget: Option<CaptureBudget>,
    reserved: usize,
    held: usize,
    limit: usize,
}

#[derive(Debug, Clone)]
pub struct Frame {
    /// Position among the frames of both directions.
    pub sequence: u64,
    pub turn: Option<u64>,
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
            segment: 0,
            budget: None,
            reserved: 0,
            held: 0,
            limit,
        }
    }

    pub fn with_budget(mut self, budget: Option<CaptureBudget>) -> Self {
        self.budget = budget;
        self
    }

    pub fn push(&mut self, sequence: u64, at_ms: i64, data: FrameData) {
        self.push_turn(sequence, at_ms, None, data);
    }

    pub fn push_turn(&mut self, sequence: u64, at_ms: i64, turn: Option<u64>, data: FrameData) {
        let len = match &data {
            FrameData::Data(bytes) | FrameData::Binary(bytes) => bytes.len(),
            FrameData::Close { reason, .. } => reason.len(),
        };
        self.push_lazy(sequence, at_ms, turn, len, || data);
    }

    /// The frame is copied only after admission, in particular for WS text.
    pub fn push_lazy(
        &mut self,
        sequence: u64,
        at_ms: i64,
        turn: Option<u64>,
        len: usize,
        data: impl FnOnce() -> FrameData,
    ) {
        self.size += len as u64;
        // Tiny and empty messages also occupy space in the frame vector.
        if self.partial
            || len > self.limit - self.held
            || self.frames.len() > self.limit / size_of::<Frame>()
        {
            self.partial = true;
            return;
        }
        if let Some(budget) = &self.budget {
            let slots = if self.frames.len() == self.frames.capacity() {
                (self.frames.len() * 2).max(4)
            } else {
                self.frames.capacity()
            };
            let total = self.held + len + slots * size_of::<Frame>();
            if total > self.reserved {
                let need = total - self.reserved;
                // Grow in pages to avoid a contended atomic for every delta.
                let page = need.max(4096);
                if budget.acquire(page) {
                    self.reserved += page;
                } else if page != need && budget.acquire(need) {
                    self.reserved += need;
                } else {
                    self.partial = true;
                    return;
                }
            }
        }
        self.held += len;
        self.frames.push(Frame {
            sequence,
            turn,
            at_ms,
            data: data(),
        });
    }

    /// Rotate only at an event boundary. Move frames into the released part
    /// without cloning their buffers. Empty segments are never generated.
    pub fn take_segment(&mut self) -> Option<Self> {
        if self.is_empty() {
            return None;
        }
        let mut next = Self::new(self.direction, self.turn, self.format.clone(), self.limit);
        next.segment = self.segment + 1;
        next.budget = self.budget.clone();
        Some(std::mem::replace(self, next))
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0 && self.frames.is_empty() && !self.partial
    }
    pub fn is_empty_tail(&self) -> bool {
        self.segment != 0 && self.is_empty()
    }
    pub fn segment(&self) -> u64 {
        self.segment
    }
    pub fn partial(&self) -> bool {
        self.partial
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
        self.release();
        self.frames = Vec::new();
        self.held = 0;
        self.partial = true;
    }
}

impl BodyCapture {
    fn release(&mut self) {
        if let Some(budget) = &self.budget
            && self.reserved > 0
        {
            budget
                .used
                .fetch_sub(std::mem::take(&mut self.reserved), Relaxed);
        }
    }
}

impl Drop for BodyCapture {
    fn drop(&mut self) {
        self.release();
    }
}
