//! Host paths bind to the same operation markers as channels and converters.
use super::{Limits, dispatch};
use axum::{
    Extension, Router,
    extract::{MatchedPath, Request, State},
    routing::{MethodFilter, on},
};
use gproxy::{
    Gateway,
    protocol::{
        Dialect, DuplexOperation, HttpOperation, Operation, Transport,
        operation::{claude as c, gemini as g, openai as o},
    },
};
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Binding {
    Native(Operation),
    Shared(Operation, Operation),
    ModelAction,
    ModelResource,
    FileAction,
}

use Binding::*;

// Keep each verb and path next to the native operation it selects.
macro_rules! routes {
    ($($method:ident $path:literal => $binding:expr;)*) => {
        &[$((MethodFilter::$method, $path, $binding)),*]
    };
}

const ROUTES: &[(MethodFilter, &str, Binding)] = routes! {
    POST "/v1/chat/completions" => Native(o::ChatCompletion::OPERATION);
    POST "/v1/responses" => Native(o::Responses::OPERATION);
    GET "/v1/responses" => Native(o::ResponsesWebSocket::OPERATION);
    POST "/v1/responses/input_tokens" => Native(o::CountTokens::OPERATION);
    POST "/v1/responses/compact" => Native(o::Compact::OPERATION);
    GET "/v1/responses/{id}" => Native(o::RetrieveResponse::OPERATION);
    DELETE "/v1/responses/{id}" => Native(o::DeleteResponse::OPERATION);
    POST "/v1/responses/{id}/cancel" => Native(o::CancelResponse::OPERATION);
    POST "/v1/memories/trace_summarize" => Native(o::SummarizeMemory::OPERATION);
    POST "/v1/messages" => Native(c::Messages::OPERATION);
    POST "/v1/messages/count_tokens" => Native(c::CountTokens::OPERATION);
    POST "/v1beta/models/{*model}" => ModelAction;
    POST "/v1/models/{*model}" => ModelAction;

    POST "/v1/conversations" => Native(o::CreateConversation::OPERATION);
    GET "/v1/conversations/{id}" => Native(o::RetrieveConversation::OPERATION);
    POST "/v1/conversations/{id}" => Native(o::UpdateConversation::OPERATION);
    DELETE "/v1/conversations/{id}" => Native(o::DeleteConversation::OPERATION);
    GET "/v1/conversations/{id}/items" => Native(o::ListConversationItems::OPERATION);
    POST "/v1/conversations/{id}/items" => Native(o::CreateConversationItems::OPERATION);
    GET "/v1/conversations/{id}/items/{item}" => Native(o::RetrieveConversationItem::OPERATION);
    DELETE "/v1/conversations/{id}/items/{item}" => Native(o::DeleteConversationItem::OPERATION);
    POST "/v1beta/interactions" => Native(g::CreateInteraction::OPERATION);
    GET "/v1beta/interactions/{id}" => Native(g::RetrieveInteraction::OPERATION);
    DELETE "/v1beta/interactions/{id}" => Native(g::DeleteInteraction::OPERATION);
    POST "/v1beta/interactions/{id}/cancel" => Native(g::CancelInteraction::OPERATION);
    POST "/v1/interactions" => Native(g::CreateInteraction::OPERATION);
    GET "/v1/interactions/{id}" => Native(g::RetrieveInteraction::OPERATION);
    DELETE "/v1/interactions/{id}" => Native(g::DeleteInteraction::OPERATION);
    POST "/v1/interactions/{id}/cancel" => Native(g::CancelInteraction::OPERATION);

    GET "/v1/models" => Shared(o::ListModels::OPERATION, c::ListModels::OPERATION);
    GET "/v1/models/{*model}" => Shared(o::GetModel::OPERATION, c::GetModel::OPERATION);
    GET "/v1beta/models" => Native(g::ListModels::OPERATION);
    GET "/v1beta/models/{*model}" => ModelResource;

    POST "/v1/embeddings" => Native(o::CreateEmbedding::OPERATION);
    POST "/v1/moderations" => Native(o::CreateModeration::OPERATION);
    POST "/v1/rerank" => Native(o::Rerank::OPERATION);
    POST "/v1/decisions" => Native(o::CreateDecision::OPERATION);
    POST "/v1beta/decisions" => Native(g::CreateDecision::OPERATION);
    POST "/v1/search" => Native(o::WebSearch::OPERATION);
    POST "/v1/alpha/search" => Native(o::WebSearch::OPERATION);
    POST "/alpha/search" => Native(o::WebSearch::OPERATION);

    POST "/v1/files" => Shared(o::UploadFile::OPERATION, c::UploadFile::OPERATION);
    GET "/v1/files" => Shared(o::ListFiles::OPERATION, c::ListFiles::OPERATION);
    GET "/v1/files/{id}" => Shared(o::RetrieveFile::OPERATION, c::RetrieveFile::OPERATION);
    DELETE "/v1/files/{id}" => Shared(o::DeleteFile::OPERATION, c::DeleteFile::OPERATION);
    GET "/v1/files/{id}/content" => Shared(o::RetrieveFileContent::OPERATION, c::RetrieveFileContent::OPERATION);
    POST "/upload/v1beta/files" => Native(g::UploadFile::OPERATION);
    POST "/v1beta/files" => Native(g::UploadFile::OPERATION);
    GET "/v1beta/files" => Native(g::ListFiles::OPERATION);
    GET "/v1beta/files/{id}" => FileAction;
    DELETE "/v1beta/files/{id}" => Native(g::DeleteFile::OPERATION);

    POST "/v1/images/generations" => Native(o::CreateImage::OPERATION);
    POST "/v1/images/edits" => Native(o::EditImage::OPERATION);
    POST "/v1/videos" => Native(o::CreateVideo::OPERATION);
    GET "/v1/videos" => Native(o::ListVideos::OPERATION);
    GET "/v1/videos/{id}" => Native(o::RetrieveVideo::OPERATION);
    DELETE "/v1/videos/{id}" => Native(o::DeleteVideo::OPERATION);
    GET "/v1/videos/{id}/content" => Native(o::DownloadVideoContent::OPERATION);
    GET "/v1beta/operations/{id}" => Native(g::FetchVideoOperation::OPERATION);
    POST "/v1/audio/speech" => Native(o::CreateSpeech::OPERATION);
    POST "/v1/audio/transcriptions" => Native(o::CreateTranscription::OPERATION);
    POST "/v1/audio/translations" => Native(o::CreateTranslation::OPERATION);
    POST "/v1/audio/voices" => Native(o::CreateVoice::OPERATION);
    POST "/v1beta/voices" => Native(g::CreateVoice::OPERATION);
    GET "/v1beta/voices" => Native(g::ListVoices::OPERATION);
    GET "/v1beta/voices/{id}" => Native(g::GetVoice::OPERATION);
    DELETE "/v1beta/voices/{id}" => Native(g::DeleteVoice::OPERATION);

    GET "/v1/realtime" => Native(o::Realtime::OPERATION);
    POST "/v1/realtime/calls" => Native(o::CreateRealtimeCall::OPERATION);
    POST "/v1/realtime/calls/{id}/hangup" => Native(o::HangupRealtimeCall::OPERATION);
    POST "/v1/realtime/client_secrets" => Native(o::CreateRealtimeClientSecret::OPERATION);
    GET "/v1/realtime/translations" => Native(o::RealtimeTranslation::OPERATION);
    POST "/v1/realtime/translations/client_secrets" => Native(o::CreateRealtimeTranslationClientSecret::OPERATION);
    POST "/v1/live" => Native(o::CreateLiveCall::OPERATION);
    GET "/v1/live" => Native(o::Realtime::OPERATION);
    GET "/v1/live/{id}" => Native(o::Realtime::OPERATION);
    POST "/v1/live/sessions" => Native(o::CreateLiveSession::OPERATION);
    GET "/v1/live/sessions" => Native(o::Live::OPERATION);
    GET "/v1/live/sessions/{id}/attach" => Native(o::Live::OPERATION);
    POST "/v1/live/sessions/{id}/hangup" => Native(o::HangupLiveSession::OPERATION);
    GET "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent" => Native(g::Live::OPERATION);
};

impl Binding {
    fn resolve(self, request: &Request) -> Option<Operation> {
        let path = request.uri().path();
        Some(match self {
            Native(operation) => operation,
            Shared(openai, claude) => {
                let headers = request.headers();
                if headers.contains_key("anthropic-version") {
                    claude
                } else if headers.contains_key("x-goog-api-key")
                    || request.uri().query().is_some_and(|query| {
                        form_urlencoded::parse(query.as_bytes()).any(|(name, _)| name == "key")
                    })
                {
                    match openai {
                        o::ListModels::OPERATION => g::ListModels::OPERATION,
                        o::GetModel::OPERATION => g::GetModel::OPERATION,
                        _ => openai,
                    }
                } else {
                    openai
                }
            }
            FileAction if path.ends_with(":download") => g::RetrieveFileContent::OPERATION,
            FileAction => g::RetrieveFile::OPERATION,
            // Model names may contain slashes, so one route takes the whole rest.
            ModelResource if path.contains("/operations/") => g::FetchVideoOperation::OPERATION,
            ModelResource => g::GetModel::OPERATION,
            ModelAction => match path.rsplit_once(':')?.1 {
                "generateContent" | "streamGenerateContent" => g::GenerateContent::OPERATION,
                "countTokens" => g::CountTokens::OPERATION,
                "embedContent" => g::EmbedContent::OPERATION,
                "batchEmbedContents" => g::BatchEmbedContents::OPERATION,
                "predictLongRunning" => g::PredictLongRunning::OPERATION,
                _ => return None,
            },
        })
    }
}

pub(super) fn paths() -> impl Iterator<Item = &'static str> {
    ROUTES.iter().map(|(_, path, _)| *path)
}

/// The protocol to answer in before the operation is known.
pub(super) fn dialect(request: &Request) -> Dialect {
    let path = request.extensions().get::<MatchedPath>();
    ROUTES
        .iter()
        .filter(|(_, route, _)| path.is_some_and(|path| path.as_str() == *route))
        .find_map(|(_, _, binding)| binding.resolve(request))
        .map_or(Dialect::OpenAi, |operation| operation.dialect())
}

pub(super) fn router<G: Gateway + Send + Sync + 'static>(limits: Limits) -> Router {
    let mut router = Router::new();
    for &(method, path, binding) in ROUTES {
        let handler = move |Extension(gateway): Extension<Arc<G>>,
                            State(limits): State<Limits>,
                            request: Request| async move {
            let operation = binding.resolve(&request);
            dispatch(gateway, limits, operation, request).await
        };
        // Over HTTP/2 a WebSocket is opened with CONNECT.
        let method = match binding {
            Native(operation) if operation.transport() == Transport::WebSocket => {
                method.or(MethodFilter::CONNECT)
            }
            _ => method,
        };
        router = router.route(path, on(method, handler));
    }
    router.with_state(limits)
}
