//! Whole responses keep independent candidates, item order and observed usage.
use super::{Citation, Extension, Item, Modality};
use bytes::Bytes;

#[derive(Default)]
pub struct Output {
    pub id: Option<String>,
    pub model: Option<String>,
    pub created_at: Option<std::time::SystemTime>,
    pub status: Option<Status>,
    pub candidates: Vec<Candidate>,
    pub usage: Option<Usage>,
    pub prompt_safety: Vec<SafetyRating>,
    pub service_tier: Option<String>,
    pub extensions: Vec<Extension>,
}

pub enum Status {
    Queued,
    InProgress,
    Completed,
    Incomplete { reason: Option<String> },
    Failed(GenerationError),
    Cancelled,
}

pub struct GenerationError {
    pub code: Option<String>,
    pub message: String,
    pub parameter: Option<String>,
}

pub struct Candidate {
    pub index: usize,
    pub items: Vec<Item>,
    pub finish: Option<Finish>,
    pub continuation_token: Option<String>,
    pub logprobs: Vec<Logprob>,
    pub grounding: Vec<Citation>,
    pub safety: Vec<SafetyRating>,
    pub extensions: Vec<Extension>,
}

pub enum Finish {
    EndTurn,
    StopSequence(Option<String>),
    TokenLimit,
    ToolCalls,
    PauseTurn,
    Refusal,
    Safety,
    InvalidToolCall,
    Other(String),
}

pub struct SafetyRating {
    pub category: String,
    pub probability: Option<String>,
    pub severity: Option<String>,
    pub blocked: Option<bool>,
}

pub struct Logprob {
    pub token: Token,
    pub alternatives: Vec<Token>,
}

pub struct Token {
    pub text: String,
    pub bytes: Option<Bytes>,
    pub logprob: f64,
}

/// Missing counts remain unknown. Detail counters may overlap their parent totals.
#[derive(Default)]
pub struct Usage {
    pub input: Option<u64>,
    /// Whether the reported input total already counts cached tokens.
    pub input_includes_cache_read: Option<bool>,
    pub input_includes_cache_write: Option<bool>,
    pub output: Option<u64>,
    pub total: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning: Option<u64>,
    pub tool_input: Option<u64>,
    pub accepted_prediction: Option<u64>,
    pub rejected_prediction: Option<u64>,
    pub input_by_modality: Vec<ModalityCount>,
    pub output_by_modality: Vec<ModalityCount>,
    pub extensions: Vec<Extension>,
}

pub struct ModalityCount {
    pub modality: Modality,
    pub tokens: u64,
}
