//! Shared speech, translation and transcription settings from Generating content.md.
use crate::Rest;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AudioTranscriptionConfig {
    #[serde(alias = "language_codes")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_codes: Option<Vec<String>> = None,
    #[serde(alias = "language_auto")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_auto: Option<LanguageAuto> = None,
    #[serde(alias = "language_hints")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_hints: Option<LanguageHints> = None,
    #[serde(alias = "custom_vocabulary")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_vocabulary: Option<Vec<String>> = None,
    #[serde(alias = "adaptation_phrases")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptation_phrases: Option<Vec<String>> = None,
    #[serde(alias = "word_timestamp")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_timestamp: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diarization: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<AudioTranscriptionMode> = None,
    /// Existing text that `SMART` mode edits by voice.
    #[serde(alias = "source_text")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LanguageAuto {
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LanguageHints {
    #[serde(alias = "language_codes")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_codes: Option<Vec<String>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum AudioTranscriptionMode {
    #[serde(rename = "MODE_UNSPECIFIED")]
    ModeUnspecified,
    #[serde(rename = "VERBATIM")]
    Verbatim,
    #[serde(rename = "SMART")]
    Smart,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TranslationConfig {
    #[serde(alias = "echo_target_language")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub echo_target_language: Option<bool> = None,
    #[serde(alias = "target_language_code")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_language_code: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpeechMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AudioTranscription {
    pub text: String,
    #[serde(alias = "speaker_label")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_label: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<WordInfo>> = None,
    #[serde(alias = "language_code")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WordInfo {
    pub word: String,
    #[serde(alias = "start_offset")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_offset: Option<String> = None,
    #[serde(alias = "end_offset")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_offset: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
