use super::{CacheHint, Message};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub model: String,
    /// System and developer text stays where the client put it.
    pub messages: Vec<Message>,
    pub tools: Vec<Tool>,
    pub tool_choice: Option<ToolChoice>,
    pub parallel_tool_calls: Option<bool>,
    pub sampling: Sampling,
    pub reasoning: Option<ReasoningOptions>,
    pub output: Option<OutputFormat>,
    pub verbosity: Option<Level>,
    /// Responses `previous_response_id`: `messages` is only the new turn.
    pub previous_response: Option<String>,
    /// Whether the client allows the upstream to keep the response.
    pub store: Option<bool>,
    /// Stable key grouping requests that share a prompt prefix.
    pub cache_key: Option<String>,
    pub end_user: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sampling {
    pub max_output_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u64>,
    pub seed: Option<i64>,
    pub stop: Vec<String>,
}

/// Effort and budget are kept apart: which one survives depends on the target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReasoningOptions {
    pub effort: Option<Effort>,
    pub budget_tokens: Option<u64>,
    pub show: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutputFormat {
    Text,
    Json,
    Schema {
        name: Option<String>,
        schema: Value,
        strict: Option<bool>,
    },
}

/// Tools the client runs. Vendor-run tools (web search, code execution) are
/// not modelled in the MVP and are reported as `Unimplemented`.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: Option<String>,
    pub kind: ToolKind,
    pub cache: Option<CacheHint>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolKind {
    Function {
        schema: Option<Value>,
        strict: Option<bool>,
    },
    /// Input is free text, optionally constrained by a grammar.
    Text { grammar: Option<Grammar> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grammar {
    /// `lark` or `regex`.
    pub syntax: String,
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolChoice {
    Auto,
    None,
    Required,
    Named(String),
}
