use super::{Message, OutputOptions, Tool, ToolPolicy};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub model: String,
    pub previous: Option<Previous>,
    pub messages: Vec<Message>,
    pub tools: Vec<Tool>,
    pub tool_policy: ToolPolicy,
    pub sampling: Sampling,
    pub reasoning: Option<ReasoningOptions>,
    pub output: OutputOptions,
    pub cache: CacheOptions,
    pub compaction: Option<CompactionOptions>,
    pub tier: Option<Tier>,
    pub store: Option<bool>,
    pub end_user: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Previous {
    Response(String),
    Conversation(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sampling {
    pub max_output_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u64>,
    pub seed: Option<i64>,
    pub stop: Vec<String>,
    pub presence_penalty: Option<f64>,
    pub frequency_penalty: Option<f64>,
    pub logprobs: Option<u32>,
    pub candidates: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReasoningOptions {
    pub mode: Option<ReasoningMode>,
    pub effort: Option<Effort>,
    pub budget_tokens: Option<u64>,
    pub display: Option<ReasoningDisplay>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasoningMode {
    Off,
    Adaptive,
    Budgeted,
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
pub enum ReasoningDisplay {
    Hidden,
    Auto,
    Concise,
    Detailed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CacheOptions {
    pub mode: Option<CacheMode>,
    pub key: Option<String>,
    pub ttl: Option<CacheTtl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    Automatic,
    Explicit,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheMark {
    pub ttl: Option<CacheTtl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CacheTtl {
    FiveMinutes,
    ThirtyMinutes,
    OneHour,
    TwelveHours,
    OneDay,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactionOptions {
    pub threshold_tokens: Option<u64>,
    pub instructions: Option<String>,
    pub pause: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Auto,
    Standard,
    Flex,
    Priority,
    Fast,
    Batch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Model,
    Code,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebLocation {
    pub city: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
}
