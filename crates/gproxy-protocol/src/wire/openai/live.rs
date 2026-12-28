//! GPT-Live public session protocol, OpenAI reference verified 2026-10-20.
//! Legacy Codex quicksilver/AVAS types remain in realtime::rtc.
use crate::{Rest, WireRequest, WireResponse};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum LiveVoice {
    Builtin(String),
    Custom(CustomVoice),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CustomVoice {
    pub id: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveAudioFormat {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveAudioInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<LiveAudioFormat> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveAudioOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<LiveVoice> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<LiveAudioFormat> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveAudio {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<LiveAudioInput> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<LiveAudioOutput> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveDecisionsConfig {
    pub model: String,
    pub questions: Vec<super::decisions::DecisionQuestion>,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveResponsesConfig {
    pub model: String,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub instructions: Option<Option<String>> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_tokens: Option<Option<u64>> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub parallel_tool_calls: Option<Option<bool>> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning: Option<Option<super::responses::ReasoningConfig>> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub service_tier: Option<Option<String>> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub text: Option<Option<serde_json::Value>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<super::responses::Tool>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<serde_json::Value> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveDelegation {
    Client {
        #[serde(default, flatten)]
        rest: Rest,
    },
    Responses {
        responses: Box<LiveResponsesConfig>,
        #[serde(default, flatten)]
        rest: Rest,
    },
    Decisions {
        decisions: LiveDecisionsConfig,
        #[serde(default, flatten)]
        rest: Rest,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveTriggerQuestions {
    pub questions: Vec<super::decisions::DecisionQuestion>,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LiveTriggerEvent {
    #[serde(rename = "session.input_transcript.delta")]
    InputTranscriptDelta,
    #[serde(rename = "session.output_transcript.delta")]
    OutputTranscriptDelta,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LiveTriggerType {
    Decisions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveDecisionTrigger {
    #[serde(rename = "type")]
    pub type_: LiveTriggerType,
    pub event_type: LiveTriggerEvent,
    pub decisions: LiveTriggerQuestions,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveServerEventSelector {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_event: Option<serde_json::Value> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum LiveAllowedClientEvents {
    All(String),
    Events(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum LiveAllowedServerEvents {
    All(String),
    Events(Vec<LiveServerEventSelector>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveDataChannelConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_client_events: Option<LiveAllowedClientEvents> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_server_events: Option<LiveAllowedServerEvents> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveClientConfig {
    pub data_channel: LiveDataChannelConfig,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSessionConfig {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<LiveAudio> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<LiveClientConfig> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub delegation: Option<Option<LiveDelegation>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_items: Option<Vec<serde_json::Value>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggers: Option<Vec<LiveDecisionTrigger>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSipDigest {
    #[serde(rename = "type")]
    pub type_: String,
    pub username: String,
    pub password: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSipTrunk {
    pub provider_url: String,
    pub caller_number: String,
    pub auth: LiveSipDigest,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveCreateTransport {
    Webrtc {
        sdp: String,
        #[serde(default, flatten)]
        rest: Rest,
    },
    Sip {
        destination: String,
        trunk: LiveSipTrunk,
        #[serde(default, flatten)]
        rest: Rest,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveResponseTransport {
    Webrtc {
        sdp: String,
        #[serde(default, flatten)]
        rest: Rest,
    },
    Sip {
        #[serde(default, flatten)]
        rest: Rest,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateLiveSessionRequestBody {
    pub session: LiveSessionConfig,
    pub transport: LiveCreateTransport,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSessionId {
    pub id: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateLiveSessionResponseBody {
    pub session: LiveSessionId,
    pub transport: LiveResponseTransport,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSessionUsage {
    pub seconds: f64,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveDecisionResult {
    pub model: String,
    pub answers: Vec<super::decisions::DecisionAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<super::responses::ResponseUsage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveDecisionStreamEvent {
    #[serde(rename = "type")]
    pub type_: String,
    pub decision: LiveDecisionResult,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum LiveDelegatedEvent {
    Decision(Box<LiveDecisionStreamEvent>),
    Response(Box<super::responses::stream::StreamEvent>),
    Other(serde_json::Value),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveServerEvent {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<LiveSessionConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub delegation_id: Option<Option<String>> = None,
    #[serde(
        default,
        deserialize_with = "crate::wire::openai::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub trigger_id: Option<Option<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_type: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<LiveDelegatedEvent> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<LiveSessionUsage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveClientEvent {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<serde_json::Value> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

pub type CreateLiveSessionRequest = WireRequest<CreateLiveSessionRequestBody>;
pub type CreateLiveSessionResponse = WireResponse<CreateLiveSessionResponseBody>;
