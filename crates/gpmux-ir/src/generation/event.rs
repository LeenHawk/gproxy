//! Streaming deltas can arrive before IDs, names or complete JSON are available.
use super::{Citation, Finish, GenerationError, Item, Logprob, Output, Part, Status, Usage};
use bytes::Bytes;

pub struct Event {
    pub sequence: Option<u64>,
    pub body: EventBody,
}

pub enum EventBody {
    Started {
        id: Option<String>,
        model: Option<String>,
    },
    Status(Status),
    ItemStarted {
        at: ItemIndex,
        item: Box<Item>,
    },
    PartStarted {
        at: PartIndex,
        part: Box<Part>,
    },
    Delta {
        at: PartIndex,
        delta: Delta,
    },
    ToolDelta {
        at: ItemIndex,
        part: Option<usize>,
        delta: ToolDelta,
    },
    PartDone {
        at: PartIndex,
        snapshot: Option<Box<Part>>,
    },
    ItemDone {
        at: ItemIndex,
        snapshot: Option<Box<Item>>,
    },
    CandidateDone {
        candidate: usize,
        finish: Finish,
    },
    Usage {
        mode: UsageMode,
        counts: Box<Usage>,
    },
    Completed {
        snapshot: Option<Box<Output>>,
    },
    Failed(GenerationError),
}

pub struct ItemIndex {
    pub candidate: usize,
    pub item: usize,
}

pub struct PartIndex {
    pub item: ItemIndex,
    pub part: usize,
}

pub enum Delta {
    Text {
        text: String,
        logprobs: Vec<Logprob>,
    },
    Refusal(String),
    Reasoning(String),
    Summary {
        index: usize,
        text: String,
    },
    Signature(Bytes),
    /// Grounding is often reported after the answer, so the part, and even its item, can
    /// have ended before.
    Citation(Citation),
    Audio(Bytes),
    Transcript(String),
    PartialImage {
        index: usize,
        data: Bytes,
    },
    Compaction(String),
}

pub enum ToolDelta {
    ItemId(String),
    CallId(String),
    Name(String),
    Arguments(Bytes),
    Text(String),
    Code(String),
}

pub enum UsageMode {
    Increment,
    Snapshot,
}
