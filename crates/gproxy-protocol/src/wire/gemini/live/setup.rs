use super::LiveContent;
use super::{LiveInt64, generation::LiveGenerationConfig, realtime::RealtimeInputConfig};
use crate::Rest;
use crate::gemini::Tool;
pub use crate::gemini::audio::{
    AudioTranscriptionConfig, AudioTranscriptionMode, LanguageAuto, LanguageHints,
};
use crate::gemini::content::SafetySetting;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BidiGenerateContentSetup {
    pub model: String,
    #[serde(alias = "generation_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_config: Option<LiveGenerationConfig> = None,
    #[serde(alias = "system_instruction")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_instruction: Option<LiveContent> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<Tool>> = None,
    #[serde(alias = "realtime_input_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realtime_input_config: Option<RealtimeInputConfig> = None,
    #[serde(alias = "session_resumption")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_resumption: Option<SessionResumptionConfig> = None,
    #[serde(alias = "context_window_compression")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_compression: Option<ContextWindowCompressionConfig> = None,
    #[serde(alias = "input_audio_transcription")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_audio_transcription: Option<AudioTranscriptionConfig> = None,
    #[serde(alias = "output_audio_transcription")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_audio_transcription: Option<AudioTranscriptionConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proactivity: Option<ProactivityConfig> = None,
    #[serde(alias = "history_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_config: Option<HistoryConfig> = None,
    #[serde(alias = "avatar_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_config: Option<AvatarConfig> = None,
    #[serde(alias = "safety_settings")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety_settings: Option<Vec<SafetySetting>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<std::collections::BTreeMap<String, String>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionResumptionConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContextWindowCompressionConfig {
    #[serde(alias = "sliding_window")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sliding_window: Option<SlidingWindow> = None,
    #[serde(alias = "trigger_tokens")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_tokens: Option<LiveInt64> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SlidingWindow {
    #[serde(alias = "target_tokens")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_tokens: Option<LiveInt64> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ProactivityConfig {
    #[serde(alias = "proactive_audio")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proactive_audio: Option<bool> = None,
    #[serde(alias = "proactive_video")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proactive_video: Option<bool> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HistoryConfig {
    #[serde(alias = "initial_history_in_client_content")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_history_in_client_content: Option<bool> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AvatarConfig {
    #[serde(alias = "avatar_name")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_name: Option<String> = None,
    #[serde(alias = "customized_avatar")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customized_avatar: Option<CustomizedAvatar> = None,
    #[serde(alias = "audio_bitrate_bps")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_bitrate_bps: Option<i64> = None,
    #[serde(alias = "video_bitrate_bps")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_bitrate_bps: Option<i64> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CustomizedAvatar {
    #[serde(alias = "image_mime_type")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_mime_type: Option<String> = None,
    #[serde(alias = "image_data")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_data: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BidiGenerateContentSetupComplete {
    #[serde(alias = "session_id")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String> = None,
    #[serde(alias = "voice_consent_signature")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_consent_signature: Option<VoiceConsentSignature> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VoiceConsentSignature {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
