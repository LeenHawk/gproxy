use super::Part;
use crate::Usage;

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub id: Option<String>,
    pub model: Option<String>,
    pub parts: Vec<Part>,
    /// `None`: the upstream gave no reason.
    pub stop: Option<Stop>,
    pub usage: Option<Usage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    End,
    MaxTokens,
    ToolCall,
    Sequence(Option<String>),
    Refused,
    /// The vendor's own word for a reason not listed here.
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub display_name: Option<String>,
    pub created_at: Option<i64>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    /// The vendor's own code, passed on where the target has a field for it.
    pub code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidRequest,
    Authentication,
    Permission,
    NotFound,
    TooLarge,
    RateLimited,
    Overloaded,
    Upstream,
}
