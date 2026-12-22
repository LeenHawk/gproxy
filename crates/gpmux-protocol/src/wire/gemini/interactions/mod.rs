//! Native Gemini Interactions API, checked against
//! <https://ai.google.dev/api/interactions.md.txt> on 2026-11-04.
//!
//! This is a distinct operation surface from GenerateContent: server-side
//! state, agents, background runs and step events remain native. Model and
//! agent names stay open strings as the upstream adds new versions.
//! Path ids and api_version/stream/last_event_id query parameters belong to
//! WireRequest, never to JSON request bodies.
mod content;
mod stream;
mod usage;
pub use content::*;
pub use stream::*;
pub use usage::*;

use crate::Rest;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Create with either model or agent; output-only resource fields are absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateInteractionRequestBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<InteractionInput> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_instruction: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_config: Option<InteractionGenerationConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_config: Option<InteractionAgentConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_interaction_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_token: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<std::collections::BTreeMap<String, String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_config: Option<Value> = None,
    /// `{"mode":"off"}` or `"off"`: no cache writes for this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<InteractionTool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub safety_settings: Vec<InteractionSafetySetting>,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)]
pub enum InteractionInput {
    Text(String),
    Items(Vec<InteractionInputItem>),
    Content(InteractionContent),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum InteractionInputItem {
    Step(InteractionStep),
    Content(InteractionContent),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Interaction {
    pub id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String> = None,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<InteractionStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<InteractionUsage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_interaction_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_token: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String> = None,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<InteractionError>,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionGenerationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_summaries: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_speech_config: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_config: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcription_config: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_function_call_arguments: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionAgentConfig {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_summaries: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_total_tokens: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visualization: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaborative_planning: Option<bool> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionSafetySetting {
    #[serde(rename = "type")]
    pub type_: String,
    pub threshold: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

pub type CreateInteractionRequest = crate::WireRequest<CreateInteractionRequestBody>;
pub type InteractionResponse = crate::WireResponse<Interaction>;

/// The routed inference target; agents use the same catalog and permission
/// checks as model names, but remain in the native `agent` selector on wire.
pub fn request_target(value: &Value) -> Option<&str> {
    value.get("model").or_else(|| value.get("agent"))?.as_str()
}

/// Native retrieval/resumption query. api_version selects routing when supplied;
/// it is independent of the resource id and never inserted into the JSON body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RetrieveInteractionQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_id: Option<String> = None,
}
