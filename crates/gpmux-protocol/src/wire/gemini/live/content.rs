//! Live content extends the current shared Part with Developer API audio
//! transcription and media processing fields, confirmed by _Part_to_mldev.
use super::realtime::LiveBlob;
use super::server::BidiGenerateContentTranscription;
use crate::Rest;
use crate::gemini::content::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LiveContent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<LivePart>> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LivePart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought: Option<bool> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "thought_signature")]
    pub thought_signature: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "part_metadata")]
    pub part_metadata: Option<crate::JsonObject> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "media_resolution")]
    pub media_resolution: Option<MediaResolution> = None,
    #[serde(alias = "speech_metadata", skip_serializing_if = "Option::is_none")]
    pub speech_metadata: Option<crate::gemini::audio::SpeechMetadata> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "inline_data")]
    pub inline_data: Option<LiveBlob> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "function_call")]
    pub function_call: Option<FunctionCall> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "function_response")]
    pub function_response: Option<FunctionResponse> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "file_data")]
    pub file_data: Option<FileData> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "executable_code")]
    pub executable_code: Option<ExecutableCode> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "code_execution_result")]
    pub code_execution_result: Option<CodeExecutionResult> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "tool_call")]
    pub tool_call: Option<ToolCall> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "tool_response")]
    pub tool_response: Option<ToolResponse> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "video_metadata")]
    pub video_metadata: Option<VideoMetadata> = None,
    #[serde(
        alias = "audio_transcription",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub audio_transcription: Option<BidiGenerateContentTranscription> = None,
    #[serde(
        alias = "media_processing",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub media_processing: Option<LiveMediaProcessing> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

pub use crate::gemini::content::MediaProcessing as LiveMediaProcessing;
