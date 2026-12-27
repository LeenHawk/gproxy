//! Native Realtime wire DTOs. Source definitions are cited on each object.
//! Verified with Realtime.md and openai-python snapshot
//! e12b81d3bbf644ec7045e152d69bc4b68d69cd48 (2026-09-13).
//! <https://github.com/openai/openai-python/tree/e12b81d3bbf644ec7045e152d69bc4b68d69cd48/src/openai/types/realtime>
use super::{
    ConversationCreatedEvent, ConversationItem, ConversationItemAdded, ConversationItemCreateEvent,
    ConversationItemCreatedEvent, ConversationItemDeleteEvent, ConversationItemDeletedEvent,
    ConversationItemDone, ConversationItemInputAudioTranscriptionCompletedEvent,
    ConversationItemInputAudioTranscriptionDeltaEvent,
    ConversationItemInputAudioTranscriptionFailedEvent,
    ConversationItemInputAudioTranscriptionSegment, ConversationItemRetrieveEvent,
    ConversationItemTruncateEvent, ConversationItemTruncatedEvent, InputAudioBufferAppendEvent,
    InputAudioBufferClearEvent, InputAudioBufferClearedEvent, InputAudioBufferCommitEvent,
    InputAudioBufferCommittedEvent, InputAudioBufferDtmfEventReceivedEvent,
    InputAudioBufferSpeechStartedEvent, InputAudioBufferSpeechStoppedEvent,
    InputAudioBufferTimeoutTriggered, McpListToolsCompleted, McpListToolsFailed,
    McpListToolsInProgress, OutputAudioBufferClearEvent, RateLimitsUpdatedEvent,
    RealtimeErrorEvent, ResponseAudioDeltaEvent, ResponseAudioDoneEvent,
    ResponseAudioTranscriptDeltaEvent, ResponseAudioTranscriptDoneEvent, ResponseCancelEvent,
    ResponseContentPartAddedEvent, ResponseContentPartDoneEvent, ResponseCreateEvent,
    ResponseCreatedEvent, ResponseDoneEvent, ResponseFunctionCallArgumentsDeltaEvent,
    ResponseFunctionCallArgumentsDoneEvent, ResponseMcpCallArgumentsDelta,
    ResponseMcpCallArgumentsDone, ResponseMcpCallCompleted, ResponseMcpCallFailed,
    ResponseMcpCallInProgress, ResponseOutputItemAddedEvent, ResponseOutputItemDoneEvent,
    ResponseTextDeltaEvent, ResponseTextDoneEvent, SessionCreatedEvent, SessionUpdateEvent,
    SessionUpdatedEvent,
};
use crate::Rest;
use serde::{Deserialize, Serialize};

pub type HandshakeRequest = crate::WireRequest<()>;
pub type HandshakeResponse = crate::WireResponse<()>;

// Source: `openai/types/realtime/realtime_client_event.py`, `RealtimeClientEvent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(tag = "type")]
#[allow(clippy::large_enum_variant)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum RealtimeClientEvent {
    #[serde(rename = "conversation.item.create")]
    ConversationItemCreateEvent(ConversationItemCreateEvent),
    #[serde(rename = "conversation.item.delete")]
    ConversationItemDeleteEvent(ConversationItemDeleteEvent),
    #[serde(rename = "conversation.item.retrieve")]
    ConversationItemRetrieveEvent(ConversationItemRetrieveEvent),
    #[serde(rename = "conversation.item.truncate")]
    ConversationItemTruncateEvent(ConversationItemTruncateEvent),
    #[serde(rename = "input_audio_buffer.append")]
    InputAudioBufferAppendEvent(InputAudioBufferAppendEvent),
    #[serde(rename = "input_audio_buffer.clear")]
    InputAudioBufferClearEvent(InputAudioBufferClearEvent),
    #[serde(rename = "output_audio_buffer.clear")]
    OutputAudioBufferClearEvent(OutputAudioBufferClearEvent),
    #[serde(rename = "input_audio_buffer.commit")]
    InputAudioBufferCommitEvent(InputAudioBufferCommitEvent),
    #[serde(rename = "response.cancel")]
    ResponseCancelEvent(ResponseCancelEvent),
    #[serde(rename = "response.create")]
    ResponseCreateEvent(ResponseCreateEvent),
    #[serde(rename = "session.update")]
    SessionUpdateEvent(SessionUpdateEvent),
}

// Source: `openai/types/realtime/realtime_server_event.py`, `RealtimeServerEvent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(tag = "type")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum RealtimeServerEvent {
    #[serde(rename = "conversation.created")]
    ConversationCreatedEvent(ConversationCreatedEvent),
    #[serde(rename = "conversation.item.created")]
    ConversationItemCreatedEvent(ConversationItemCreatedEvent),
    #[serde(rename = "conversation.item.deleted")]
    ConversationItemDeletedEvent(ConversationItemDeletedEvent),
    #[serde(rename = "conversation.item.input_audio_transcription.completed")]
    ConversationItemInputAudioTranscriptionCompletedEvent(
        ConversationItemInputAudioTranscriptionCompletedEvent,
    ),
    #[serde(rename = "conversation.item.input_audio_transcription.delta")]
    ConversationItemInputAudioTranscriptionDeltaEvent(
        ConversationItemInputAudioTranscriptionDeltaEvent,
    ),
    #[serde(rename = "conversation.item.input_audio_transcription.failed")]
    ConversationItemInputAudioTranscriptionFailedEvent(
        ConversationItemInputAudioTranscriptionFailedEvent,
    ),
    #[serde(rename = "conversation.item.retrieved")]
    ConversationItemRetrieved(ConversationItemRetrieved),
    #[serde(rename = "conversation.item.truncated")]
    ConversationItemTruncatedEvent(ConversationItemTruncatedEvent),
    #[serde(rename = "error")]
    RealtimeErrorEvent(RealtimeErrorEvent),
    #[serde(rename = "input_audio_buffer.cleared")]
    InputAudioBufferClearedEvent(InputAudioBufferClearedEvent),
    #[serde(rename = "input_audio_buffer.committed")]
    InputAudioBufferCommittedEvent(InputAudioBufferCommittedEvent),
    #[serde(rename = "input_audio_buffer.dtmf_event_received")]
    InputAudioBufferDtmfEventReceivedEvent(InputAudioBufferDtmfEventReceivedEvent),
    #[serde(rename = "input_audio_buffer.speech_started")]
    InputAudioBufferSpeechStartedEvent(InputAudioBufferSpeechStartedEvent),
    #[serde(rename = "input_audio_buffer.speech_stopped")]
    InputAudioBufferSpeechStoppedEvent(InputAudioBufferSpeechStoppedEvent),
    #[serde(rename = "rate_limits.updated")]
    RateLimitsUpdatedEvent(RateLimitsUpdatedEvent),
    #[serde(rename = "response.output_audio.delta")]
    ResponseAudioDeltaEvent(ResponseAudioDeltaEvent),
    #[serde(rename = "response.output_audio.done")]
    ResponseAudioDoneEvent(ResponseAudioDoneEvent),
    #[serde(rename = "response.output_audio_transcript.delta")]
    ResponseAudioTranscriptDeltaEvent(ResponseAudioTranscriptDeltaEvent),
    #[serde(rename = "response.output_audio_transcript.done")]
    ResponseAudioTranscriptDoneEvent(ResponseAudioTranscriptDoneEvent),
    #[serde(rename = "response.content_part.added")]
    ResponseContentPartAddedEvent(ResponseContentPartAddedEvent),
    #[serde(rename = "response.content_part.done")]
    ResponseContentPartDoneEvent(ResponseContentPartDoneEvent),
    #[serde(rename = "response.created")]
    ResponseCreatedEvent(ResponseCreatedEvent),
    #[serde(rename = "response.done")]
    ResponseDoneEvent(ResponseDoneEvent),
    #[serde(rename = "response.function_call_arguments.delta")]
    ResponseFunctionCallArgumentsDeltaEvent(ResponseFunctionCallArgumentsDeltaEvent),
    #[serde(rename = "response.function_call_arguments.done")]
    ResponseFunctionCallArgumentsDoneEvent(ResponseFunctionCallArgumentsDoneEvent),
    #[serde(rename = "response.output_item.added")]
    ResponseOutputItemAddedEvent(ResponseOutputItemAddedEvent),
    #[serde(rename = "response.output_item.done")]
    ResponseOutputItemDoneEvent(ResponseOutputItemDoneEvent),
    #[serde(rename = "response.output_text.delta")]
    ResponseTextDeltaEvent(ResponseTextDeltaEvent),
    #[serde(rename = "response.output_text.done")]
    ResponseTextDoneEvent(ResponseTextDoneEvent),
    #[serde(rename = "session.created")]
    SessionCreatedEvent(SessionCreatedEvent),
    #[serde(rename = "session.updated")]
    SessionUpdatedEvent(SessionUpdatedEvent),
    #[serde(rename = "output_audio_buffer.started")]
    RealtimeServerEventOutputAudioBufferStarted(RealtimeServerEventOutputAudioBufferStarted),
    #[serde(rename = "output_audio_buffer.stopped")]
    RealtimeServerEventOutputAudioBufferStopped(RealtimeServerEventOutputAudioBufferStopped),
    #[serde(rename = "output_audio_buffer.cleared")]
    RealtimeServerEventOutputAudioBufferCleared(RealtimeServerEventOutputAudioBufferCleared),
    #[serde(rename = "conversation.item.added")]
    ConversationItemAdded(ConversationItemAdded),
    #[serde(rename = "conversation.item.done")]
    ConversationItemDone(ConversationItemDone),
    #[serde(rename = "input_audio_buffer.timeout_triggered")]
    InputAudioBufferTimeoutTriggered(InputAudioBufferTimeoutTriggered),
    #[serde(rename = "conversation.item.input_audio_transcription.segment")]
    ConversationItemInputAudioTranscriptionSegment(ConversationItemInputAudioTranscriptionSegment),
    #[serde(rename = "mcp_list_tools.in_progress")]
    McpListToolsInProgress(McpListToolsInProgress),
    #[serde(rename = "mcp_list_tools.completed")]
    McpListToolsCompleted(McpListToolsCompleted),
    #[serde(rename = "mcp_list_tools.failed")]
    McpListToolsFailed(McpListToolsFailed),
    #[serde(rename = "response.mcp_call_arguments.delta")]
    ResponseMcpCallArgumentsDelta(ResponseMcpCallArgumentsDelta),
    #[serde(rename = "response.mcp_call_arguments.done")]
    ResponseMcpCallArgumentsDone(ResponseMcpCallArgumentsDone),
    #[serde(rename = "response.mcp_call.in_progress")]
    ResponseMcpCallInProgress(ResponseMcpCallInProgress),
    #[serde(rename = "response.mcp_call.completed")]
    ResponseMcpCallCompleted(ResponseMcpCallCompleted),
    #[serde(rename = "response.mcp_call.failed")]
    ResponseMcpCallFailed(ResponseMcpCallFailed),
}

// Source: `openai/types/realtime/realtime_server_event.py`, `ConversationItemRetrieved`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConversationItemRetrieved {
    pub event_id: String,
    pub item: ConversationItem,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

// Source: `openai/types/realtime/realtime_server_event.py`, `OutputAudioBufferStarted`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RealtimeServerEventOutputAudioBufferStarted {
    pub event_id: String,
    pub response_id: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

// Source: `openai/types/realtime/realtime_server_event.py`, `OutputAudioBufferStopped`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RealtimeServerEventOutputAudioBufferStopped {
    pub event_id: String,
    pub response_id: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

// Source: `openai/types/realtime/realtime_server_event.py`, `OutputAudioBufferCleared`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RealtimeServerEventOutputAudioBufferCleared {
    pub event_id: String,
    pub response_id: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
