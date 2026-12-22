//! Token counts as every dialect reports them, in one vocabulary.

use serde::{Deserialize, Serialize};

/// `None` means the upstream did not report the counter; zero is a reported
/// zero. The input counters are disjoint: their sum is the whole prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Prompt tokens neither read from nor written to a cache.
    pub input: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write_5m: Option<u64>,
    pub cache_write_1h: Option<u64>,
    /// All generated tokens, reasoning included.
    pub output: Option<u64>,
    /// The part of `output` spent on reasoning.
    pub reasoning: Option<u64>,
}

/// Reads usage off a response that is forwarded unchanged. It must tolerate
/// anything: an event it does not know is skipped, never an error.
pub trait UsageReader: Send {
    fn push(&mut self, chunk: &[u8]);
    /// The latest reading. Valid after an interrupted stream too.
    fn usage(&self) -> Option<Usage>;
}
