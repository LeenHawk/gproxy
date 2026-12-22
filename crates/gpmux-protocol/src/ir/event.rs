use super::{Citation, Error, PartKind, Signature, Stop};
use crate::Usage;

/// Order: `Start`, then parts, then `Finish` or `Error`. Parts may overlap;
/// `index` says which one a delta belongs to. `Usage` may come at any point.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Start {
        id: Option<String>,
        model: Option<String>,
    },
    /// The part as it stands when it opens, usually still empty.
    PartStart {
        index: usize,
        part: PartKind,
    },
    Delta {
        index: usize,
        delta: Delta,
    },
    PartEnd {
        index: usize,
    },
    Usage(Usage),
    Finish {
        stop: Option<Stop>,
    },
    /// The answer failed after it began. Nothing follows.
    Error(Error),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    /// Appended to text, refusal or reasoning, whichever the part is.
    Text(String),
    /// Appended to a tool call's input.
    ToolInput(String),
    Signature(Signature),
    Citation(Citation),
}
