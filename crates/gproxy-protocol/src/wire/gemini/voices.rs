//! Gemini Voices API (`/v1beta/voices`), audited 2026-10-01.
//! Source: upstream_docs/gemini/docs/Voices.md and the official Interactions OpenAPI.
//! Bodies and query parameters use snake_case. Voice IDs stay in the URL path.
//! These wire types do not provision voices or implement gateway routing.
use crate::{Rest, WireRequest, WireResponse};
use serde::{Deserialize, Serialize};

pub type CreateVoiceRequest = WireRequest<CreateVoiceRequestBody>;
pub type CreateVoiceResponse = WireResponse<Voice>;
pub type ListVoicesRequest = WireRequest<()>;
pub type ListVoicesResponse = WireResponse<ListVoicesResponseBody>;
pub type GetVoiceRequest = WireRequest<()>;
pub type GetVoiceResponse = WireResponse<Voice>;
pub type DeleteVoiceRequest = WireRequest<()>;
pub type DeleteVoiceResponse = WireResponse<DeleteVoiceResponseBody>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateVoiceRequestBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<bool> = None,
    pub voice: Voice,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListVoicesResponseBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voices: Option<Vec<Voice>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeleteVoiceResponseBody {
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Voice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String> = None,
    /// Output only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire_time: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gender: Option<String> = None,
    /// Output only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String> = None,
    /// Output only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persona: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pitch: Option<Pitch> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompted: Option<PromptedVoice> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String> = None,
    /// Input only; the server does not return consent or reference recordings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replicated: Option<ReplicatedVoice> = None,
    /// Output only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_audio: Option<AudioData> = None,
    #[serde(rename = "type")]
    pub type_: VoiceType,
    /// Output only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Pitch {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PromptedVoice {
    pub input: String,
    /// Existing voice to remix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_voice: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReplicatedVoice {
    pub consent_audio: AudioData,
    pub source_audio: AudioData,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AudioData {
    pub data: String,
    pub mime_type: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum VoiceType {
    Replicated,
    Prompted,
    Prebuilt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Usage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_tokens_by_modality: Option<Vec<ModalityTokens>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grounding_tool_count: Option<Vec<GroundingToolCount>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_input_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens_by_modality: Option<Vec<ModalityTokens>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens_by_modality: Option<Vec<ModalityTokens>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_tokens_by_modality: Option<Vec<ModalityTokens>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_cached_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_input_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_output_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_thought_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tool_use_tokens: Option<i64> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModalityTokens {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modality: Option<ResponseModality> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<i64> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GroundingToolCount {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub type_: Option<GroundingToolType> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ResponseModality {
    Text,
    Image,
    Audio,
    Video,
    Document,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum GroundingToolType {
    GoogleSearch,
    GoogleMaps,
    Retrieval,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListVoicesQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gender: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_size: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_token: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persona: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pitch: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub type_: Option<Vec<String>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
