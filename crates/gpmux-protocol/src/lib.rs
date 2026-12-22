//! Native wire types, transport envelopes and operation identities.
#![forbid(unsafe_code)]

extern crate self as gpmux_protocol;

pub mod operation;
pub mod transport;
pub mod wire;

pub use operation::{DuplexOperation, HttpOperation, StreamingOperation};
pub use transport::{Request as WireRequest, Response as WireResponse};
pub use wire::{claude, gemini, openai};

/// Undeclared fields retained by native codecs for same-dialect round trips.
pub type Rest = serde_json::Map<String, serde_json::Value>;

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
    CreateDecision,
    WebSearch,
}
