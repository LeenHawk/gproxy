use super::{Part, Tier};
use crate::Usage;

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub id: Option<String>,
    pub model: Option<String>,
    pub created_at: Option<i64>,
    pub candidates: Vec<Candidate>,
    pub usage: Option<Usage>,
    pub tier: Option<Tier>,
    pub container: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub parts: Vec<Part>,
    pub stop: Option<Stop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    End,
    MaxTokens,
    ContextFull,
    ToolCall,
    Sequence(Option<String>),
    Paused,
    Compacted,
    Refused {
        category: Option<String>,
        explanation: Option<String>,
    },
    Filtered(Option<String>),
    MalformedToolCall,
    Interrupted,
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenLogprob {
    pub token: String,
    pub bytes: Option<Vec<u8>>,
    pub logprob: f64,
    pub top: Vec<TopLogprob>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TopLogprob {
    pub token: String,
    pub bytes: Option<Vec<u8>>,
    pub logprob: f64,
}
