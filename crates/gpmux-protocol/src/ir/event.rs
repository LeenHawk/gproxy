use super::{Citation, Error, Media, Part, ReasoningKind, Sealed, Stop, Tier, TokenLogprob};
use crate::Usage;
use bytes::Bytes;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Start {
        id: Option<String>,
        model: Option<String>,
        created_at: Option<i64>,
    },
    PartStart {
        at: PartIndex,
        part: Part,
    },
    Delta {
        at: PartIndex,
        delta: Delta,
    },
    PartEnd {
        at: PartIndex,
    },
    Stop {
        candidate: u32,
        stop: Option<Stop>,
    },
    Usage(Usage),
    Tier(Tier),
    Container(String),
    Ping,
    End,
    Error(Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PartIndex {
    pub candidate: u32,
    pub part: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    ReasoningBlock(ReasoningKind),
    ToolInput(String),
    Sealed(Sealed),
    Citation(Citation),
    Logprobs(Vec<TokenLogprob>),
    Audio(Bytes),
    Transcript(String),
    ImagePreview(Media),
}
