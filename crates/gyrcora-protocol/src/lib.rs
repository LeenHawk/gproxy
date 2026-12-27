//! Native wire types, transport envelopes and operation identities.
//!
//! ```
//! #![feature(default_field_values)]
//! use gyrcora_protocol::claude::generate_content::GenerateContentRequestBody;
//!
//! let request = GenerateContentRequestBody {
//!     max_tokens: 128,
//!     messages: vec![],
//!     model: "example".into(),
//!     ..
//! };
//! assert_eq!(request.stream, None);
//! assert!(request.rest.is_empty());
//! ```
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod operation;
pub mod transport;
pub mod wire;

pub use operation::{DuplexOperation, HttpOperation, StreamingOperation};
pub use transport::{Request as WireRequest, Response as WireResponse};
pub use wire::{claude, gemini, openai};

/// Undeclared fields retained by native codecs for same-dialect round trips.
pub type Rest = std::collections::BTreeMap<String, serde_json::Value>;

/// Declared JSON objects keep their native representation, separate from extension fields.
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

/// Runtime identity for routing. Obtain it from a typed operation declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Operation {
    pub(crate) dialect: Dialect,
    pub(crate) kind: OperationKind,
    pub(crate) transport: Transport,
}

impl Operation {
    pub const fn dialect(self) -> Dialect {
        self.dialect
    }
    pub const fn kind(self) -> OperationKind {
        self.kind
    }
    pub const fn transport(self) -> Transport {
        self.transport
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    OpenAi,
    OpenAiChat,
    OpenAiResponses,
    Claude,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transport {
    Http,
    WebSocket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperationKind {
    GenerateContent,
    CountTokens,
    CreateEmbedding,
    BatchEmbedContents,
    ListModels,
    GetModel,
    UploadFile,
    ListFiles,
    RetrieveFile,
    RetrieveFileContent,
    DeleteFile,
    CreateConversation,
    RetrieveConversation,
    UpdateConversation,
    DeleteConversation,
    ListConversationItems,
    CreateConversationItems,
    RetrieveConversationItem,
    DeleteConversationItem,
    RetrieveResponse,
    CancelResponse,
    DeleteResponse,
    CompactContent,
    SummarizeMemory,
    CreateVoice,
    ListVoices,
    GetVoice,
    DeleteVoice,
    CreateSpeech,
    CreateTranscription,
    CreateTranslation,
    CreateImage,
    EditImage,
    CreateVideo,
    RetrieveVideo,
    ListVideos,
    DeleteVideo,
    DownloadVideoContent,
    ConnectRealtime,
    CreateRealtimeCall,
    HangupRealtimeCall,
    CreateRealtimeClientSecret,
    ConnectRealtimeTranslation,
    CreateRealtimeTranslationClientSecret,
    ConnectLive,
    CreateLiveCall,
    CreateLiveSession,
    HangupLiveSession,
    CreateModeration,
    Rerank,
    CreateInteraction,
    RetrieveInteraction,
    CancelInteraction,
    DeleteInteraction,
    CreateDecision,
    WebSearch,
}

impl Dialect {
    /// Stable name for configuration and rule predicates.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiResponses => "openai_responses",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
        }
    }
}

impl OperationKind {
    /// Stable name for configuration and rule predicates.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GenerateContent => "generate_content",
            Self::CountTokens => "count_tokens",
            Self::CreateEmbedding => "create_embedding",
            Self::BatchEmbedContents => "batch_embed_contents",
            Self::ListModels => "list_models",
            Self::GetModel => "get_model",
            Self::UploadFile => "upload_file",
            Self::ListFiles => "list_files",
            Self::RetrieveFile => "retrieve_file",
            Self::RetrieveFileContent => "retrieve_file_content",
            Self::DeleteFile => "delete_file",
            Self::CreateConversation => "create_conversation",
            Self::RetrieveConversation => "retrieve_conversation",
            Self::UpdateConversation => "update_conversation",
            Self::DeleteConversation => "delete_conversation",
            Self::ListConversationItems => "list_conversation_items",
            Self::CreateConversationItems => "create_conversation_items",
            Self::RetrieveConversationItem => "retrieve_conversation_item",
            Self::DeleteConversationItem => "delete_conversation_item",
            Self::RetrieveResponse => "retrieve_response",
            Self::CancelResponse => "cancel_response",
            Self::DeleteResponse => "delete_response",
            Self::CompactContent => "compact_content",
            Self::SummarizeMemory => "summarize_memory",
            Self::CreateVoice => "create_voice",
            Self::ListVoices => "list_voices",
            Self::GetVoice => "get_voice",
            Self::DeleteVoice => "delete_voice",
            Self::CreateSpeech => "create_speech",
            Self::CreateTranscription => "create_transcription",
            Self::CreateTranslation => "create_translation",
            Self::CreateImage => "create_image",
            Self::EditImage => "edit_image",
            Self::CreateVideo => "create_video",
            Self::RetrieveVideo => "retrieve_video",
            Self::ListVideos => "list_videos",
            Self::DeleteVideo => "delete_video",
            Self::DownloadVideoContent => "download_video_content",
            Self::ConnectRealtime => "connect_realtime",
            Self::CreateRealtimeCall => "create_realtime_call",
            Self::HangupRealtimeCall => "hangup_realtime_call",
            Self::CreateRealtimeClientSecret => "create_realtime_client_secret",
            Self::ConnectRealtimeTranslation => "connect_realtime_translation",
            Self::CreateRealtimeTranslationClientSecret => {
                "create_realtime_translation_client_secret"
            }
            Self::ConnectLive => "connect_live",
            Self::CreateLiveCall => "create_live_call",
            Self::CreateLiveSession => "create_live_session",
            Self::HangupLiveSession => "hangup_live_session",
            Self::CreateModeration => "create_moderation",
            Self::Rerank => "rerank",
            Self::CreateInteraction => "create_interaction",
            Self::RetrieveInteraction => "retrieve_interaction",
            Self::CancelInteraction => "cancel_interaction",
            Self::DeleteInteraction => "delete_interaction",
            Self::CreateDecision => "create_decision",
            Self::WebSearch => "web_search",
        }
    }
}
