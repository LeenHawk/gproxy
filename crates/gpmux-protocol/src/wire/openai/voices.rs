//! Custom voice creation, OpenAI reference verified 2026-10-20.
use crate::{Rest, WireRequest, WireResponse};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreatePromptVoiceRequestBody {
    #[serde(rename = "type")]
    pub type_: PromptVoiceType,
    pub name: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_hint: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PromptVoiceType {
    Prompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum VoiceSource {
    Prompt,
    AudioSample,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Voice {
    pub id: String,
    pub created_at: u64,
    pub name: String,
    pub object: String,
    #[serde(rename = "type")]
    pub type_: VoiceSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateSampleVoiceMultipartForm {
    pub name: String,
    pub consent: String,
    pub audio_sample: crate::transport::Part,
    #[cfg_attr(feature = "schema", schemars(rename = "type"))]
    pub type_: Option<VoiceSource> = None,
}
pub type CreatePromptVoiceRequest = WireRequest<CreatePromptVoiceRequestBody>;
pub type CreateSampleVoiceRequest = WireRequest<CreateSampleVoiceMultipartForm>;
pub type CreateVoiceResponse = WireResponse<Voice>;
