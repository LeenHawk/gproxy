//! Native operation markers bind a runtime identity to concrete wire types.
//! A marker describes a protocol contract, independent of channel support.
//!
//! ```
//! use gyrcora_protocol::operation::{HttpOperation, StreamingOperation, openai::ChatCompletion};
//! use gyrcora_protocol::wire::openai::chat;
//!
//! let operation = ChatCompletion::OPERATION;
//! let _: Option<<ChatCompletion as StreamingOperation>::Event> = None::<chat::ChatCompletionChunk>;
//! ```

use crate::Operation;

/// Request and response include HTTP metadata. Failed HTTP exchanges retain
/// the original status, headers and body, including non-JSON provider errors.
pub trait HttpOperation {
    const OPERATION: Operation;
    type Request;
    type Response;
    type Error;
}

/// A decoded event is independent of transport chunks and stream framing.
/// EventError covers errors encoded separately from the normal event type.
pub trait StreamingOperation: HttpOperation {
    type Event;
    type EventError;
}

/// Handshake metadata and application events have independent lifetimes.
/// An error inside ServerEvent stays there. Error is for separate error messages.
pub trait DuplexOperation {
    const OPERATION: Operation;
    type Handshake;
    type Accepted;
    type ClientEvent;
    type ServerEvent;
    type Error;
}

/// The HTTP Content-Type selects one of these two native request shapes.
pub enum JsonOrMultipart<J, M> {
    Json(J),
    Multipart(M),
}

macro_rules! http {
    ($name:ident, $dialect:ident, $kind:ident, $request:ty, $response:ty $(, $event:ty, $error:ty)? $(,)?) => {
        pub struct $name;

        impl super::HttpOperation for $name {
            const OPERATION: crate::Operation = crate::Operation {
                dialect: crate::Dialect::$dialect,
                kind: crate::OperationKind::$kind,
                transport: crate::Transport::Http,
            };
            type Request = $request;
            type Response = $response;
            type Error = crate::transport::Response;
        }

        $(impl super::StreamingOperation for $name {
            type Event = $event;
            type EventError = $error;
        })?
    };
}

macro_rules! duplex {
    ($name:ident, $dialect:ident, $kind:ident, $handshake:ty, $accepted:ty, $client:ty, $server:ty, $error:ty $(,)?) => {
        pub struct $name;

        impl super::DuplexOperation for $name {
            const OPERATION: crate::Operation = crate::Operation {
                dialect: crate::Dialect::$dialect,
                kind: crate::OperationKind::$kind,
                transport: crate::Transport::WebSocket,
            };
            type Handshake = $handshake;
            type Accepted = $accepted;
            type ClientEvent = $client;
            type ServerEvent = $server;
            type Error = $error;
        }
    };
}

// These names are shared but resolve to each dialect's own DTOs.
macro_rules! resources {
    ($dialect:ident) => {
        http!(
            ListModels,
            $dialect,
            ListModels,
            models::ListModelsRequest,
            models::ListModelsResponse
        );
        http!(
            GetModel,
            $dialect,
            GetModel,
            models::GetModelRequest,
            models::GetModelResponse
        );
        http!(
            UploadFile,
            $dialect,
            UploadFile,
            files::UploadFileRequest,
            files::UploadFileResponse
        );
        http!(
            ListFiles,
            $dialect,
            ListFiles,
            files::ListFilesRequest,
            files::ListFilesResponse
        );
        http!(
            RetrieveFile,
            $dialect,
            RetrieveFile,
            files::RetrieveFileRequest,
            files::RetrieveFileResponse
        );
        http!(
            RetrieveFileContent,
            $dialect,
            RetrieveFileContent,
            files::RetrieveFileContentRequest,
            files::RetrieveFileContentResponse
        );
        http!(
            DeleteFile,
            $dialect,
            DeleteFile,
            files::DeleteFileRequest,
            files::DeleteFileResponse
        );
    };
}

pub mod openai {
    use super::JsonOrMultipart;
    use crate::wire::openai::{
        audio, chat, compact, conversation, count_tokens, decisions, embeddings, files, images,
        live, memory, models, moderation, realtime, rerank, responses, responses::websocket, video,
        voices, web_search,
    };
    use std::convert::Infallible;

    resources!(OpenAi);
    http!(
        Compact,
        OpenAiResponses,
        CompactContent,
        compact::CompactRequest,
        compact::CompactResponse
    );
    http!(
        CreateConversation,
        OpenAiResponses,
        CreateConversation,
        conversation::CreateConversationRequest,
        conversation::CreateConversationResponse
    );
    http!(
        RetrieveConversation,
        OpenAiResponses,
        RetrieveConversation,
        crate::WireRequest<()>,
        crate::WireResponse<conversation::ConversationResponseBody>
    );
    http!(
        UpdateConversation,
        OpenAiResponses,
        UpdateConversation,
        crate::WireRequest<conversation::UpdateConversationRequestBody>,
        crate::WireResponse<conversation::ConversationResponseBody>
    );
    http!(
        DeleteConversation,
        OpenAiResponses,
        DeleteConversation,
        crate::WireRequest<()>,
        crate::WireResponse<conversation::Deleted>
    );
    http!(
        ListConversationItems,
        OpenAiResponses,
        ListConversationItems,
        crate::WireRequest<()>,
        crate::WireResponse<conversation::Items>
    );
    http!(
        CreateConversationItems,
        OpenAiResponses,
        CreateConversationItems,
        crate::WireRequest<conversation::CreateItemsRequestBody>,
        crate::WireResponse<conversation::Items>
    );
    http!(
        RetrieveConversationItem,
        OpenAiResponses,
        RetrieveConversationItem,
        crate::WireRequest<()>,
        crate::WireResponse<crate::JsonObject>
    );
    http!(
        DeleteConversationItem,
        OpenAiResponses,
        DeleteConversationItem,
        crate::WireRequest<()>,
        crate::WireResponse<conversation::ConversationResponseBody>
    );
    http!(
        RetrieveResponse,
        OpenAiResponses,
        RetrieveResponse,
        crate::WireRequest<()>,
        responses::GenerateContentResponse,
        responses::stream::StreamEvent,
        Infallible
    );
    http!(
        CancelResponse,
        OpenAiResponses,
        CancelResponse,
        crate::WireRequest<()>,
        crate::WireResponse<responses::GenerateContentResponseBody>
    );
    http!(
        DeleteResponse,
        OpenAiResponses,
        DeleteResponse,
        crate::WireRequest<()>,
        crate::WireResponse<conversation::Deleted>
    );
    http!(
        SummarizeMemory,
        OpenAi,
        SummarizeMemory,
        memory::MemorySummarizeRequest,
        memory::MemorySummarizeResponse
    );
    http!(CreateVoice, OpenAi, CreateVoice,
        JsonOrMultipart<voices::CreatePromptVoiceRequest, voices::CreateSampleVoiceRequest>,
        voices::CreateVoiceResponse);
    // Hangup IDs are in the path. Keep the provider's response body opaque.
    http!(
        HangupRealtimeCall,
        OpenAi,
        HangupRealtimeCall,
        crate::WireRequest<()>,
        crate::WireResponse
    );
    http!(
        HangupLiveSession,
        OpenAi,
        HangupLiveSession,
        crate::WireRequest<()>,
        crate::WireResponse
    );
    http!(
        ChatCompletion,
        OpenAiChat,
        GenerateContent,
        chat::GenerateContentRequest,
        chat::GenerateContentResponse,
        chat::ChatCompletionChunk,
        chat::StreamError
    );
    http!(
        Responses,
        OpenAiResponses,
        GenerateContent,
        responses::GenerateContentRequest,
        responses::GenerateContentResponse,
        responses::stream::StreamEvent,
        Infallible
    );
    http!(
        CountTokens,
        OpenAiResponses,
        CountTokens,
        count_tokens::CountTokensRequest,
        count_tokens::CountTokensResponse
    );

    // Preserve stream_id and generate on the WebSocket envelopes.
    duplex!(
        ResponsesWebSocket,
        OpenAiResponses,
        GenerateContent,
        websocket::HandshakeRequest,
        websocket::HandshakeResponse,
        websocket::RequestMessage,
        websocket::ServerMessage,
        websocket::ErrorMessage
    );
    duplex!(
        Realtime,
        OpenAi,
        ConnectRealtime,
        realtime::HandshakeRequest,
        realtime::HandshakeResponse,
        realtime::RealtimeClientEvent,
        realtime::RealtimeServerEvent,
        Infallible
    );
    duplex!(
        RealtimeTranslation,
        OpenAi,
        ConnectRealtimeTranslation,
        realtime::HandshakeRequest,
        realtime::HandshakeResponse,
        realtime::RealtimeTranslationClientEvent,
        realtime::RealtimeTranslationServerEvent,
        Infallible
    );
    duplex!(
        Live,
        OpenAi,
        ConnectLive,
        crate::transport::Handshake,
        crate::transport::Response<()>,
        live::LiveClientEvent,
        live::LiveServerEvent,
        Infallible
    );

    http!(
        CreateRealtimeCall,
        OpenAi,
        CreateRealtimeCall,
        realtime::CreateRealtimeCallRequest,
        realtime::CreateRealtimeCallResponse
    );
    http!(
        CreateLiveCall,
        OpenAi,
        CreateLiveCall,
        realtime::CreateLiveCallRequest,
        realtime::CreateLiveCallResponse
    );
    http!(
        CreateLiveSession,
        OpenAi,
        CreateLiveSession,
        live::CreateLiveSessionRequest,
        live::CreateLiveSessionResponse
    );
    http!(
        CreateRealtimeClientSecret,
        OpenAi,
        CreateRealtimeClientSecret,
        realtime::CreateRealtimeClientSecretRequest,
        realtime::CreateRealtimeClientSecretResponse
    );
    http!(
        CreateRealtimeTranslationClientSecret,
        OpenAi,
        CreateRealtimeTranslationClientSecret,
        realtime::CreateRealtimeTranslationClientSecretRequest,
        realtime::CreateRealtimeTranslationClientSecretResponse
    );

    http!(
        CreateSpeech,
        OpenAi,
        CreateSpeech,
        audio::CreateSpeechRequest,
        audio::CreateSpeechResponse,
        audio::SpeechAudioEvent,
        Infallible
    );
    http!(
        CreateTranscription,
        OpenAi,
        CreateTranscription,
        audio::CreateTranscriptionRequest,
        audio::CreateTranscriptionResponse,
        audio::TranscriptionStreamEvent,
        Infallible
    );
    http!(
        CreateTranslation,
        OpenAi,
        CreateTranslation,
        audio::CreateTranslationRequest,
        audio::CreateTranslationResponse
    );
    http!(
        CreateImage,
        OpenAi,
        CreateImage,
        images::CreateImageRequest,
        images::CreateImageResponse,
        images::ImageGenerationStreamEvent,
        Infallible
    );
    http!(EditImage, OpenAi, EditImage,
        JsonOrMultipart<images::EditImageJsonRequest, images::EditImageMultipartRequest>,
        images::EditImageResponse, images::ImageEditStreamEvent, Infallible);

    // The native video API and the OpenRouter-compatible extension have different shapes.
    http!(CreateVideo, OpenAi, CreateVideo,
        JsonOrMultipart<video::NativeCreateVideoRequest, video::NativeCreateVideoMultipartRequest>,
        video::NativeCreateVideoResponse);
    http!(
        RetrieveVideo,
        OpenAi,
        RetrieveVideo,
        video::NativeRetrieveVideoRequest,
        video::NativeRetrieveVideoResponse
    );
    http!(
        ListVideos,
        OpenAi,
        ListVideos,
        video::NativeListVideosRequest,
        video::NativeListVideosResponse
    );
    http!(
        DeleteVideo,
        OpenAi,
        DeleteVideo,
        video::NativeDeleteVideoRequest,
        video::NativeDeleteVideoResponse
    );
    http!(
        DownloadVideoContent,
        OpenAi,
        DownloadVideoContent,
        video::NativeDownloadVideoRequest,
        video::NativeDownloadVideoResponse
    );

    http!(
        CreateEmbedding,
        OpenAi,
        CreateEmbedding,
        embeddings::CreateEmbeddingRequest,
        embeddings::CreateEmbeddingResponse
    );
    http!(
        CreateModeration,
        OpenAi,
        CreateModeration,
        moderation::CreateModerationRequest,
        moderation::CreateModerationResponse
    );
    http!(
        Rerank,
        OpenAi,
        Rerank,
        rerank::RerankRequest,
        rerank::RerankResponse
    );
    http!(
        CreateDecision,
        OpenAi,
        CreateDecision,
        decisions::CreateDecisionRequest,
        decisions::CreateDecisionResponse
    );
    http!(
        WebSearch,
        OpenAi,
        WebSearch,
        web_search::WebSearchRequest,
        web_search::WebSearchResponse
    );
}

pub mod claude {
    use crate::wire::claude::{count_tokens, files, generate_content, models, stream};

    resources!(Claude);
    http!(
        Messages,
        Claude,
        GenerateContent,
        generate_content::GenerateContentRequest,
        generate_content::GenerateContentResponse,
        stream::StreamEvent,
        std::convert::Infallible
    );
    http!(
        CountTokens,
        Claude,
        CountTokens,
        count_tokens::CountTokensRequest,
        count_tokens::CountTokensResponse
    );
}

pub mod gemini {
    use crate::wire::gemini::{
        count_tokens, decisions, embeddings, files, generate_content, interactions, live, models,
        stream, video, voices,
    };
    use std::convert::Infallible;

    resources!(Gemini);
    http!(
        CreateVoice,
        Gemini,
        CreateVoice,
        voices::CreateVoiceRequest,
        voices::CreateVoiceResponse
    );
    http!(
        ListVoices,
        Gemini,
        ListVoices,
        voices::ListVoicesRequest,
        voices::ListVoicesResponse
    );
    http!(
        GetVoice,
        Gemini,
        GetVoice,
        voices::GetVoiceRequest,
        voices::GetVoiceResponse
    );
    http!(
        DeleteVoice,
        Gemini,
        DeleteVoice,
        voices::DeleteVoiceRequest,
        voices::DeleteVoiceResponse
    );
    http!(
        GenerateContent,
        Gemini,
        GenerateContent,
        generate_content::GenerateContentRequest,
        generate_content::GenerateContentResponse,
        stream::StreamChunk,
        Infallible
    );
    http!(
        CountTokens,
        Gemini,
        CountTokens,
        count_tokens::CountTokensRequest,
        count_tokens::CountTokensResponse
    );
    http!(
        CreateInteraction,
        Gemini,
        CreateInteraction,
        interactions::CreateInteractionRequest,
        interactions::InteractionResponse,
        interactions::InteractionStreamEvent,
        Infallible
    );
    http!(
        RetrieveInteraction,
        Gemini,
        RetrieveInteraction,
        crate::WireRequest<()>,
        interactions::InteractionResponse,
        interactions::InteractionStreamEvent,
        Infallible
    );
    http!(
        CancelInteraction,
        Gemini,
        CancelInteraction,
        crate::WireRequest<()>,
        interactions::InteractionResponse
    );
    http!(
        DeleteInteraction,
        Gemini,
        DeleteInteraction,
        crate::WireRequest<()>,
        crate::transport::Response
    );
    duplex!(
        Live,
        Gemini,
        ConnectLive,
        live::LiveRequest,
        live::LiveResponse,
        live::LiveClientMessage,
        live::LiveServerMessage,
        Infallible
    );
    http!(
        EmbedContent,
        Gemini,
        CreateEmbedding,
        embeddings::EmbedContentRequest,
        embeddings::EmbedContentResponse
    );
    http!(
        BatchEmbedContents,
        Gemini,
        BatchEmbedContents,
        embeddings::BatchEmbedContentsRequest,
        embeddings::BatchEmbedContentsResponse
    );
    http!(
        CreateDecision,
        Gemini,
        CreateDecision,
        decisions::CreateDecisionRequest,
        decisions::CreateDecisionResponse
    );
    http!(
        PredictLongRunning,
        Gemini,
        CreateVideo,
        video::PredictLongRunningRequest,
        video::PredictLongRunningResponse
    );
    http!(
        FetchVideoOperation,
        Gemini,
        RetrieveVideo,
        video::FetchVideoOperationRequest,
        video::FetchVideoOperationResponse
    );
    // The returned download URI is resolved on the owning channel.
    http!(
        DownloadVideoContent,
        Gemini,
        DownloadVideoContent,
        crate::WireRequest<()>,
        crate::transport::Response
    );
}
