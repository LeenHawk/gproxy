//! Request controls stay independent of the target's defaults and capabilities.
use super::{Extension, Field, Item, Json, Message, Part, Tool, ToolChoice};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Input {
    pub model: Option<String>,
    pub instructions: Field<Vec<Message>>,
    pub items: Field<Vec<Item>>,
    pub multi_agent: Field<MultiAgent>,
    pub continuation: Field<Continuation>,
    pub context: Context,
    pub sampling: Sampling,
    pub reasoning: Field<Reasoning>,
    pub output: OutputConfig,
    pub tools: Field<Vec<Tool>>,
    pub tool_choice: Field<ToolChoice>,
    pub parallel_tool_calls: Field<bool>,
    pub max_tool_calls: Field<u64>,
    pub safety: Vec<SafetySetting>,
    pub stream: Field<bool>,
    pub stream_options: Field<StreamOptions>,
    pub background: Field<bool>,
    pub store: Field<bool>,
    pub service_tier: Field<String>,
    pub user: Field<String>,
    pub safety_identifier: Field<String>,
    pub metadata: Field<BTreeMap<String, String>>,
    pub extensions: Vec<Extension>,
}

pub struct MultiAgent {
    pub enabled: bool,
    pub max_concurrent_subagents: Option<u32>,
}

pub enum Continuation {
    PreviousResponse(String),
    Conversation(String),
    PreviousMessage(String),
    ContinuationToken(String),
}

#[derive(Default)]
pub struct Context {
    pub cached_content: Field<String>,
    pub cache_key: Field<String>,
    pub cache_retention: Field<String>,
    pub cache_control: Field<CacheControl>,
    pub truncation: Field<Truncation>,
    pub edits: Field<Vec<ContextEdit>>,
    pub prompt: Field<PromptTemplate>,
    pub container: Field<String>,
}

pub struct PromptTemplate {
    pub id: String,
    pub version: Option<String>,
    pub variables: BTreeMap<String, Part>,
}

pub struct CacheControl {
    pub kind: String,
    pub ttl: Option<String>,
}

pub enum Truncation {
    Auto,
    Disabled,
}

pub enum ContextEdit {
    Compact {
        threshold_tokens: Option<u64>,
        instructions: Option<String>,
    },
    ClearToolUses {
        keep: Option<u64>,
        exclude: Vec<String>,
    },
    ClearThinking {
        keep_turns: Option<u64>,
    },
}

#[derive(Default)]
pub struct Sampling {
    pub candidates: Field<u32>,
    pub max_output_tokens: Field<u64>,
    pub max_completion_tokens: Field<u64>,
    pub temperature: Field<f64>,
    pub top_p: Field<f64>,
    pub top_k: Field<u64>,
    pub seed: Field<i64>,
    pub stop: Field<Vec<String>>,
    pub frequency_penalty: Field<f64>,
    pub presence_penalty: Field<f64>,
    pub logit_bias: Field<BTreeMap<String, f64>>,
    pub logprobs: Field<bool>,
    pub top_logprobs: Field<u32>,
}

#[derive(Default)]
pub struct Reasoning {
    pub mode: Field<ThinkingMode>,
    /// Keep exact budgets independent of effort levels.
    pub budget: Field<ThinkingBudget>,
    pub effort: Field<String>,
    pub summary: Field<String>,
    pub include_thoughts: Field<bool>,
    pub include_encrypted_content: Field<bool>,
}

pub enum ThinkingMode {
    Enabled,
    Disabled,
    Adaptive,
}
pub enum ThinkingBudget {
    Dynamic,
    Tokens(u64),
}

#[derive(Default)]
pub struct OutputConfig {
    pub modalities: Field<Vec<Modality>>,
    pub format: Field<Format>,
    pub mime_type: Field<String>,
    pub verbosity: Field<String>,
    pub audio: Field<AudioConfig>,
    pub image: Field<ImageConfig>,
    pub prediction: Field<Vec<Part>>,
    pub include: Field<Vec<String>>,
}

pub enum Modality {
    Text,
    Image,
    Audio,
    Video,
    Document,
}

pub enum Format {
    Text,
    JsonObject,
    JsonSchema {
        name: Option<String>,
        description: Option<String>,
        schema: Json,
        strict: Field<bool>,
    },
}

pub struct AudioConfig {
    pub voice: Option<String>,
    pub speakers: BTreeMap<String, String>,
    pub language: Option<String>,
    pub format: Option<String>,
    pub sample_rate_hz: Option<u32>,
    pub bit_rate: Option<u32>,
}

#[derive(Default)]
pub struct ImageConfig {
    pub size: Option<String>,
    pub aspect_ratio: Option<String>,
    pub quality: Option<String>,
    pub background: Option<String>,
    pub format: Option<String>,
    pub compression: Option<u32>,
    pub partial_images: Option<u32>,
}

pub struct SafetySetting {
    pub category: String,
    pub threshold: String,
}

#[derive(Default)]
pub struct StreamOptions {
    pub include_usage: Field<bool>,
    pub include_obfuscation: Field<bool>,
}
