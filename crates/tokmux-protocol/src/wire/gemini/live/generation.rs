use super::setup::{AudioTranscriptionConfig, VoiceConsentSignature};
use crate::Rest;
pub use crate::gemini::audio::TranslationConfig;
use crate::gemini::{content::*, generation::*};
use serde::{Deserialize, Serialize};

// GenerationConfig fields retain their native shape; endpoint support constraints
// (e.g. responseSchema is unsupported by Live) are not runtime validators here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveGenerationConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "stop_sequences")]
    pub stop_sequences: Option<Vec<String>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "response_mime_type")]
    pub response_mime_type: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "response_schema")]
    pub response_schema: Option<Schema> = None,
    #[serde(
        rename = "_responseJsonSchema",
        skip_serializing_if = "Option::is_none"
    )]
    pub response_json_schema_internal: Option<serde_json::Value> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "response_json_schema")]
    pub response_json_schema: Option<serde_json::Value> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "response_modalities")]
    pub response_modalities: Option<Vec<Modality>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "candidate_count")]
    pub candidate_count: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "max_output_tokens")]
    pub max_output_tokens: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "top_p")]
    pub top_p: Option<f64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "top_k")]
    pub top_k: Option<serde_json::Number> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "presence_penalty")]
    pub presence_penalty: Option<f64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "frequency_penalty")]
    pub frequency_penalty: Option<f64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "response_logprobs")]
    pub response_logprobs: Option<bool> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logprobs: Option<i64> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "enable_enhanced_civic_answers")]
    pub enable_enhanced_civic_answers: Option<bool> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "speech_config")]
    pub speech_config: Option<LiveSpeechConfig> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "thinking_config")]
    pub thinking_config: Option<ThinkingConfig> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "image_config")]
    pub image_config: Option<ImageConfig> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "media_resolution")]
    pub media_resolution: Option<GenerationMediaResolution> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "response_format")]
    pub response_format: Option<ResponseFormatConfig> = None,
    #[serde(
        alias = "enable_affective_dialog",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub enable_affective_dialog: Option<bool> = None,
    #[serde(
        alias = "translation_config",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub translation_config: Option<TranslationConfig> = None,
    #[serde(
        alias = "audio_transcription_config",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub audio_transcription_config: Option<AudioTranscriptionConfig> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSpeechConfig {
    #[serde(alias = "voice_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_config: Option<LiveVoiceConfig> = None,
    #[serde(alias = "multi_speaker_voice_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_speaker_voice_config: Option<LiveMultiSpeakerVoiceConfig> = None,
    #[serde(alias = "language_code")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveVoiceConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String> = None,
    #[serde(alias = "prebuilt_voice_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prebuilt_voice_config: Option<LivePrebuiltVoiceConfig> = None,
    #[serde(alias = "replicated_voice_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicated_voice_config: Option<ReplicatedVoiceConfig> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LivePrebuiltVoiceConfig {
    #[serde(alias = "voice_name")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_name: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveMultiSpeakerVoiceConfig {
    #[serde(alias = "speaker_voice_configs")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_voice_configs: Option<Vec<LiveSpeakerVoiceConfig>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveSpeakerVoiceConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String> = None,
    #[serde(alias = "voice_config")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_config: Option<LiveVoiceConfig> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReplicatedVoiceConfig {
    #[serde(alias = "mime_type")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String> = None,
    #[serde(alias = "voice_sample_audio")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_sample_audio: Option<String> = None,
    #[serde(alias = "consent_audio")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent_audio: Option<String> = None,
    #[serde(alias = "voice_consent_signature")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_consent_signature: Option<VoiceConsentSignature> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
