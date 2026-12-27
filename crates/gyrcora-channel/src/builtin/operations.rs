use super::Provider;
use gproxy_protocol::{Dialect as D, Operation as O, OperationKey};
use gyrcora_protocol::{Dialect, Operation, OperationKind as K, Transport};

pub(super) fn key(op: Operation, stream: bool) -> Option<OperationKey> {
    let dialect = match op.dialect() {
        Dialect::OpenAiResponses if op.transport() == Transport::WebSocket => {
            D::OpenAiResponsesWebSocket
        }
        Dialect::OpenAi | Dialect::OpenAiResponses => D::OpenAi,
        Dialect::OpenAiChat => D::OpenAiChat,
        Dialect::Claude => D::Claude,
        Dialect::Gemini => match op.kind() {
            K::CreateInteraction
            | K::RetrieveInteraction
            | K::CancelInteraction
            | K::DeleteInteraction => D::GeminiInteractions,
            _ => D::Gemini,
        },
    };
    let operation = match op.kind() {
        K::GenerateContent | K::CreateInteraction if stream => O::StreamGenerateContent,
        K::GenerateContent | K::CreateInteraction => O::GenerateContent,
        K::UploadFile => O::CreateFile,
        K::BatchEmbedContents => O::BatchCreateEmbedding,
        // No corresponding v4 operation. Do not claim support via a different call.
        K::CreateLiveCall
        | K::ConnectRealtimeTranslation
        | K::CreateRealtimeTranslationClientSecret => return None,
        K::RetrieveConversation
        | K::UpdateConversation
        | K::DeleteConversation
        | K::ListConversationItems
        | K::CreateConversationItems
        | K::RetrieveConversationItem
        | K::DeleteConversationItem
        | K::RetrieveResponse
        | K::CancelResponse
        | K::DeleteResponse
        | K::ListVoices
        | K::GetVoice
        | K::DeleteVoice => return None,
        K::CountTokens => O::CountTokens,
        K::CreateEmbedding => O::CreateEmbedding,
        K::ListModels => O::ListModels,
        K::GetModel => O::GetModel,
        K::ListFiles => O::ListFiles,
        K::RetrieveFile => O::RetrieveFile,
        K::RetrieveFileContent => O::RetrieveFileContent,
        K::DeleteFile => O::DeleteFile,
        K::CreateConversation => O::CreateConversation,
        K::CompactContent => O::CompactContent,
        K::SummarizeMemory => O::SummarizeMemory,
        K::CreateVoice => O::CreateVoice,
        K::CreateSpeech => O::CreateSpeech,
        K::CreateTranscription => O::CreateTranscription,
        K::CreateTranslation => O::CreateTranslation,
        K::CreateImage => O::CreateImage,
        K::EditImage => O::EditImage,
        K::CreateVideo => O::CreateVideo,
        K::RetrieveVideo => O::RetrieveVideo,
        K::ListVideos => O::ListVideos,
        K::DeleteVideo => O::DeleteVideo,
        K::DownloadVideoContent => O::DownloadVideoContent,
        K::ConnectRealtime => O::ConnectRealtime,
        K::CreateRealtimeCall => O::CreateRealtimeCall,
        K::HangupRealtimeCall => O::HangupRealtimeCall,
        K::CreateRealtimeClientSecret => O::CreateRealtimeClientSecret,
        // The v4 contract calls Gemini Live the Gemini dialect of realtime.
        K::ConnectLive if op.dialect() == Dialect::Gemini => O::ConnectRealtime,
        K::ConnectLive => O::ConnectLive,
        K::CreateLiveSession => O::CreateLiveSession,
        K::HangupLiveSession => O::HangupLiveSession,
        K::CreateModeration => O::CreateModeration,
        K::Rerank => O::Rerank,
        K::RetrieveInteraction => O::RetrieveInteraction,
        K::CancelInteraction => O::CancelInteraction,
        K::DeleteInteraction => O::DeleteInteraction,
        K::CreateDecision => O::CreateDecision,
        K::WebSearch => O::WebSearch,
    };
    Some(OperationKey { operation, dialect })
}

impl Provider {
    pub fn supports(&self, op: Operation, model: Option<&str>, stream: bool) -> bool {
        let Some(key) = key(op, stream) else {
            return false;
        };
        self.channel
            .native_dialects_for_model(self.view(), key.operation, model)
            .contains(&key.dialect)
    }
}
