//! Responses shapes added with GPT-6.3 Astra (OpenAI references, 2026-12-20):
//! persistent-reasoning timing items and the `clock` tool, audio input parts,
//! video understanding, `configuration_update` tool updates, web search
//! results and WebSocket content part buffers.
//!
//! Sources: upstream_docs/openai/docs/Create a model response.md,
//! Responses.md and Persistent reasoning.md.
use super::input::{ItemStatus, PromptCacheBreakpoint, present_nullable, present_optional};
use super::tools::{Tool, ToolExecution};
use crate::Rest;
use serde::{Deserialize, Serialize};

macro_rules! media_tag {
    ($name:ident, $variant:ident, $wire:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
        #[derive(gproxy_protocol_macros::DeclaredFields)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        pub enum $name {
            #[serde(rename = $wire)]
            $variant,
        }
    };
}

/// A plain object: declared fields plus the extension bag.
macro_rules! media_object {
    ($(#[$meta:meta])* $name:ident { $($field:tt)* }) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, Serialize, Deserialize, gproxy_protocol_macros::WireBuilder,
        )]
        #[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
        #[derive(gproxy_protocol_macros::DeclaredFields)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        pub struct $name {
            $($field)*
            #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
            pub rest: Rest,
        }
    };
}

/// An input/output item: like the other items it may carry agent attribution.
macro_rules! media_item {
    ($(#[$meta:meta])* $name:ident { $($field:tt)* }) => {
        media_object!($(#[$meta])* $name {
            #[serde(
                default,
                deserialize_with = "present_nullable",
                skip_serializing_if = "Option::is_none"
            )]
            pub agent: Option<Option<super::multi_agent::Agent>>,
            $($field)*
        });
    };
}

// ---- Persistent reasoning -------------------------------------------------

media_object!(
    /// `reasoning.experimental`: experimental reasoning capabilities.
    ReasoningExperimental {
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub persistent: Option<ReasoningPersistent>,
    }
);

media_object!(
    /// Persistent reasoning: the model works toward a goal until the deadline.
    /// Requires the `clock` tool and no `reasoning.effort`.
    ReasoningPersistent {
        pub deadline: ReasoningPersistentDeadline,
    }
);

/// `"24h"` is the only documented value; any other string is kept verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ReasoningPersistentDeadline {
    #[serde(rename = "24h")]
    TwentyFourHours,
    #[serde(untagged)]
    Other(String),
}

media_tag!(
    ReasoningDeadlineType,
    ReasoningDeadline,
    "reasoning_deadline"
);
media_tag!(
    CurrentTimeReminderType,
    CurrentTimeReminder,
    "current_time_reminder"
);
media_tag!(ClockCallType, ClockCall, "clock_call");
media_tag!(ClockCallOutputType, ClockCallOutput, "clock_call_output");

media_item!(
    /// The UTC deadline for the current turn of persistent reasoning.
    ReasoningDeadline {
        #[serde(rename = "type")]
        pub type_: ReasoningDeadlineType,
        pub id: String,
        /// RFC 3339 timestamp in UTC.
        pub deadline: String,
        pub reason: ReasoningDeadlineReason,
    }
);

/// Why the deadline item was emitted; a future reason is kept verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ReasoningDeadlineReason {
    #[serde(rename = "activated")]
    Activated,
    #[serde(rename = "turn_start")]
    TurnStart,
    #[serde(rename = "updated")]
    Updated,
    #[serde(untagged)]
    Other(String),
}

media_item!(CurrentTimeReminder {
    #[serde(rename = "type")]
    pub type_: CurrentTimeReminderType,
    pub id: String,
    /// RFC 3339 timestamp in UTC.
    pub current_time: String,
});

media_item!(
    /// The model checked the hosted clock; no client tool result is expected.
    ClockCall {
        #[serde(rename = "type")]
        pub type_: ClockCallType,
        pub id: String,
        pub call_id: String,
    }
);

media_item!(ClockCallOutput {
    #[serde(rename = "type")]
    pub type_: ClockCallOutputType,
    pub id: String,
    pub call_id: String,
    /// RFC 3339 timestamp in UTC.
    pub output: String,
});

// ---- Audio input ----------------------------------------------------------

media_tag!(ResponseInputAudioType, InputAudio, "input_audio");

media_object!(
    /// Audio in a user message or tool result: exactly one of a base64 data
    /// URL (`audio_url`) or an uploaded file (`file_id`).
    ResponseInputAudio {
        #[serde(rename = "type")]
        pub type_: ResponseInputAudioType,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub audio_url: Option<String>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub file_id: Option<String>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub format: Option<InputAudioFormat>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub prompt_cache_breakpoint: Option<Option<PromptCacheBreakpoint>>,
    }
);

media_object!(
    /// `type` is a media type: `audio/wav`, `audio/mpeg`, `audio/mp4`,
    /// `audio/webm`, `audio/ogg`, or `audio/pcm` with `sample_rate`.
    InputAudioFormat {
        #[serde(rename = "type")]
        pub type_: String,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub sample_rate: Option<i64>,
    }
);

// ---- Video understanding --------------------------------------------------

media_object!(
    /// The `video_read` tool: reads metadata, frames and audio from video
    /// references in user messages.
    VideoReadTool {
        pub execution: ToolExecution,
    }
);

media_tag!(
    ResponseInputVideoReferenceType,
    InputVideoReference,
    "input_video_reference"
);
media_tag!(
    VideoMetadataCallType,
    VideoMetadataCall,
    "video_metadata_call"
);
media_tag!(
    VideoMetadataCallOutputType,
    VideoMetadataCallOutput,
    "video_metadata_call_output"
);
media_tag!(VideoReadCallType, VideoReadCall, "video_read_call");
media_tag!(
    VideoReadCallOutputType,
    VideoReadCallOutput,
    "video_read_call_output"
);

media_object!(
    /// A video in a user message: `video_id` for a client read, `file_id` for
    /// a server read through the Files API.
    ResponseInputVideoReference {
        #[serde(rename = "type")]
        pub type_: ResponseInputVideoReferenceType,
        pub execution: ToolExecution,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub video_id: Option<String>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub file_id: Option<String>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub prompt_cache_breakpoint: Option<Option<PromptCacheBreakpoint>>,
    }
);

media_item!(VideoMetadataCall {
    #[serde(rename = "type")]
    pub type_: VideoMetadataCallType,
    pub id: String,
    pub call_id: String,
    pub execution: ToolExecution,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub file_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub video_id: Option<Option<String>>,
});

media_item!(VideoMetadataCallOutput {
    #[serde(rename = "type")]
    pub type_: VideoMetadataCallOutputType,
    pub call_id: String,
    pub output: VideoMetadataOutput,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub execution: Option<ToolExecution>,
});

/// Source video properties, or a diagnostic string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum VideoMetadataOutput {
    Metadata(VideoMetadata),
    Diagnostic(String),
}

media_object!(VideoMetadata {
    pub duration_seconds: serde_json::Number,
    pub has_audio: bool,
    pub height: i64,
    pub width: i64,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub source_fps: Option<Option<serde_json::Number>>,
});

media_item!(
    /// A request to read an interval of video. Requests replay completed calls
    /// with every field; responses may omit the interval fields.
    VideoReadCall {
        #[serde(rename = "type")]
        pub type_: VideoReadCallType,
        pub id: String,
        pub call_id: String,
        pub status: ItemStatus,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub compression: Option<Option<serde_json::Number>>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub end_seconds: Option<serde_json::Number>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub execution: Option<ToolExecution>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub file_id: Option<Option<String>>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub frames: Option<Option<VideoFrameOptions>>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub modalities: Option<Vec<VideoModality>>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub start_seconds: Option<serde_json::Number>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub video_id: Option<Option<String>>,
    }
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum VideoModality {
    Frames,
    Audio,
}

media_object!(
    /// Frame sampling, crop and resize options for a video read.
    VideoFrameOptions {
        pub fps: serde_json::Number,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub crop: Option<Option<VideoCrop>>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub size: Option<Option<VideoSize>>,
    }
);

media_object!(VideoCrop {
    pub height: i64,
    pub width: i64,
    pub x: i64,
    pub y: i64,
});

media_object!(VideoSize {
    pub height: i64,
    pub width: i64,
});

media_item!(VideoReadCallOutput {
    #[serde(rename = "type")]
    pub type_: VideoReadCallOutputType,
    pub call_id: String,
    pub execution: ToolExecution,
    pub status: ItemStatus,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub output: Option<VideoReadOutput>,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub id: Option<Option<String>>,
});

/// Timestamped frames and audio, or a diagnostic string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum VideoReadOutput {
    Media(VideoMedia),
    Diagnostic(String),
}

media_object!(VideoMedia {
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio: Option<Option<VideoAudio>>,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub frames: Option<Option<Vec<VideoFrame>>>,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub prompt_cache_breakpoint: Option<Option<PromptCacheBreakpoint>>,
});

media_object!(VideoAudio {
    pub start_seconds: serde_json::Number,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio_url: Option<String>,
});

media_object!(VideoFrame {
    pub timestamp_seconds: serde_json::Number,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub image_url: Option<String>,
});

// ---- configuration_update.tools -------------------------------------------

media_object!(
    /// `configuration_update.tools`: `add` and/or `remove`, or `replace` alone.
    ToolUpdate {
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub add: Option<Vec<ToolUpdateEntry>>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub remove: Option<Vec<ToolReference>>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub replace: Option<Vec<ToolUpdateEntry>>,
    }
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[allow(clippy::large_enum_variant)]
pub enum ToolUpdateEntry {
    Definition(ToolDefinitionEntry),
    Reference(ToolReferenceEntry),
}

media_object!(ToolDefinitionEntry {
    pub definition: Tool,
});

media_object!(ToolReferenceEntry {
    pub reference: ToolReference,
});

media_object!(
    /// Selects a declared tool: `function`/`custom` by `name` (and
    /// `namespace`), `namespace` by `name`, `mcp` by `server_label` (and
    /// method `name`), or a hosted tool by its `type` alone.
    ToolReference {
        #[serde(rename = "type")]
        pub type_: String,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub name: Option<String>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub namespace: Option<String>,
        #[serde(
            default,
            deserialize_with = "present_optional",
            skip_serializing_if = "Option::is_none"
        )]
        pub server_label: Option<String>,
    }
);

media_object!(
    /// `configuration_update.text`: the output format for later responses.
    ConfigurationText {
        pub format: super::input::TextFormat,
    }
);

// ---- Web search results ---------------------------------------------------

media_object!(
    /// `web_search.image_settings`.
    WebSearchImageSettings {
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub caption: Option<Option<bool>>,
        #[serde(
            default,
            deserialize_with = "present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        pub max_results: Option<Option<i64>>,
    }
);

media_tag!(WebSearchTextResultType, TextResult, "text_result");
media_tag!(WebSearchImageResultType, ImageResult, "image_result");

/// One `web_search_call.results` element.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::DeclaredFields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum WebSearchResult {
    Text(WebSearchTextResult),
    Image(WebSearchImageResult),
}

media_object!(WebSearchTextResult {
    #[serde(rename = "type")]
    pub type_: WebSearchTextResultType,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub snippet: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub url: Option<String>,
});

media_object!(WebSearchImageResult {
    #[serde(rename = "type")]
    pub type_: WebSearchImageResultType,
    #[wire(required)]
    pub caption: Option<String>,
    pub image_url: String,
    pub source_website_url: String,
    #[wire(required)]
    pub thumbnail_url: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub image_height: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub image_width: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub thumbnail_height: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub thumbnail_width: Option<i64>,
});

// ---- WebSocket content part buffers ---------------------------------------

media_tag!(
    ContentPartBufferReferenceType,
    ContentPartBufferReference,
    "content_part_buffer_reference"
);

media_object!(
    /// A reference to one temporary content buffer on this WebSocket
    /// connection and lane; only valid inside user-message content in
    /// `response.create`.
    ContentPartBufferReference {
        #[serde(rename = "type")]
        pub type_: ContentPartBufferReferenceType,
        pub buffer_id: String,
    }
);

media_object!(
    /// Declares the format of the audio that will be appended to a buffer.
    ContentPartBufferAudio {
        #[serde(rename = "type")]
        pub type_: ResponseInputAudioType,
        pub format: InputAudioFormat,
    }
);

media_object!(
    /// `content_part_buffer.create`: create a temporary audio buffer.
    ContentPartBufferCreate {
        pub buffer_id: String,
        pub content: ContentPartBufferAudio,
    }
);

media_object!(
    /// `content_part_buffer.append`: one base64 chunk, without a data URL prefix.
    ContentPartBufferAppend {
        pub buffer_id: String,
        pub data: String,
    }
);

media_object!(
    /// `content_part_buffer.delete`: discard a live, unused buffer.
    ContentPartBufferDelete {
        pub buffer_id: String,
    }
);

media_object!(ContentPartBufferCreated {
    pub buffer_id: String,
    pub content: ContentPartBufferAudio,
    /// Unix timestamp in seconds when this unused buffer expires.
    pub expires_at: i64,
});

media_object!(ContentPartBufferAppended {
    pub buffer_id: String,
    pub expires_at: i64,
});

media_object!(ContentPartBufferDeleted {
    pub buffer_id: String,
});

/// Server acknowledgements for content part buffer client events.
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[serde(tag = "type")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ContentPartBufferEvent {
    #[serde(rename = "content_part_buffer.created")]
    Created(ContentPartBufferCreated),
    #[serde(rename = "content_part_buffer.appended")]
    Appended(ContentPartBufferAppended),
    #[serde(rename = "content_part_buffer.deleted")]
    Deleted(ContentPartBufferDeleted),
}
