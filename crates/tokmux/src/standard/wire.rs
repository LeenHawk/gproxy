use super::model;
use crate::{
    channel::{Failure, Target},
    protocol::{
        Dialect, Operation, OperationKind, Transport,
        operation::{DuplexOperation, HttpOperation, claude as c, gemini as g, openai as o},
    },
    transport,
};
use http::{HeaderMap, HeaderName, HeaderValue, header};

static OPENAI: &[Operation] = &[
    o::ChatCompletion::OPERATION,
    o::Responses::OPERATION,
    o::CountTokens::OPERATION,
    o::Compact::OPERATION,
    o::RetrieveResponse::OPERATION,
    o::CancelResponse::OPERATION,
    o::DeleteResponse::OPERATION,
    o::CreateConversation::OPERATION,
    o::RetrieveConversation::OPERATION,
    o::UpdateConversation::OPERATION,
    o::DeleteConversation::OPERATION,
    o::ListConversationItems::OPERATION,
    o::CreateConversationItems::OPERATION,
    o::RetrieveConversationItem::OPERATION,
    o::DeleteConversationItem::OPERATION,
    o::ListModels::OPERATION,
    o::GetModel::OPERATION,
    o::UploadFile::OPERATION,
    o::ListFiles::OPERATION,
    o::RetrieveFile::OPERATION,
    o::RetrieveFileContent::OPERATION,
    o::DeleteFile::OPERATION,
    o::CreateEmbedding::OPERATION,
    o::CreateModeration::OPERATION,
    o::Rerank::OPERATION,
    o::CreateDecision::OPERATION,
    o::WebSearch::OPERATION,
    o::CreateSpeech::OPERATION,
    o::CreateTranscription::OPERATION,
    o::CreateTranslation::OPERATION,
    o::CreateImage::OPERATION,
    o::EditImage::OPERATION,
    o::CreateVideo::OPERATION,
    o::RetrieveVideo::OPERATION,
    o::ListVideos::OPERATION,
    o::DeleteVideo::OPERATION,
    o::DownloadVideoContent::OPERATION,
    o::CreateVoice::OPERATION,
    o::SummarizeMemory::OPERATION,
    o::CreateRealtimeCall::OPERATION,
    o::HangupRealtimeCall::OPERATION,
    o::CreateRealtimeClientSecret::OPERATION,
    o::CreateRealtimeTranslationClientSecret::OPERATION,
    o::CreateLiveCall::OPERATION,
    o::CreateLiveSession::OPERATION,
    o::HangupLiveSession::OPERATION,
    o::ResponsesWebSocket::OPERATION,
    o::Realtime::OPERATION,
    o::RealtimeTranslation::OPERATION,
    o::Live::OPERATION,
];
const OPENAI_SOCKETS: usize = 4;

static CLAUDE: &[Operation] = &[
    c::Messages::OPERATION,
    c::CountTokens::OPERATION,
    c::ListModels::OPERATION,
    c::GetModel::OPERATION,
    c::UploadFile::OPERATION,
    c::ListFiles::OPERATION,
    c::RetrieveFile::OPERATION,
    c::RetrieveFileContent::OPERATION,
    c::DeleteFile::OPERATION,
];

static GEMINI: &[Operation] = &[
    g::GenerateContent::OPERATION,
    g::CountTokens::OPERATION,
    g::CreateInteraction::OPERATION,
    g::RetrieveInteraction::OPERATION,
    g::CancelInteraction::OPERATION,
    g::DeleteInteraction::OPERATION,
    g::ListModels::OPERATION,
    g::GetModel::OPERATION,
    g::UploadFile::OPERATION,
    g::ListFiles::OPERATION,
    g::RetrieveFile::OPERATION,
    g::RetrieveFileContent::OPERATION,
    g::DeleteFile::OPERATION,
    g::EmbedContent::OPERATION,
    g::BatchEmbedContents::OPERATION,
    g::CreateDecision::OPERATION,
    g::PredictLongRunning::OPERATION,
    g::FetchVideoOperation::OPERATION,
    g::DownloadVideoContent::OPERATION,
    g::CreateVoice::OPERATION,
    g::ListVoices::OPERATION,
    g::GetVoice::OPERATION,
    g::DeleteVoice::OPERATION,
    g::Live::OPERATION,
];
const GEMINI_SOCKETS: usize = 1;

pub(crate) fn all() -> impl Iterator<Item = Operation> {
    OPENAI.iter().chain(CLAUDE).chain(GEMINI).copied()
}

/// Whether a channel can support the streamed reply separately.
pub(crate) fn streams(operation: Operation) -> bool {
    operation.transport() == Transport::Http
        && matches!(
            operation.kind(),
            OperationKind::GenerateContent | OperationKind::CreateInteraction
        )
}

pub(crate) fn transport_name(operation: Operation) -> &'static str {
    match operation.transport() {
        Transport::Http => "http",
        Transport::WebSocket => "websocket",
    }
}

/// The name of an operation in provider settings, `kind:dialect:transport`.
/// `:stream` follows for a streamed reply of an HTTP generation. `stream` has
/// no effect on other operations.
pub fn operation_key(operation: Operation, stream: bool) -> String {
    format!(
        "{}:{}:{}{}",
        operation.kind().as_str(),
        operation.dialect().as_str(),
        transport_name(operation),
        if stream && streams(operation) {
            ":stream"
        } else {
            ""
        }
    )
}

/// WebSocket operations are last in each table.
pub(super) fn operations(channel: &str, websocket: bool) -> &'static [Operation] {
    let (table, sockets) = match channel {
        "openai" => (OPENAI, OPENAI_SOCKETS),
        "claude" => (CLAUDE, 0),
        "gemini" => (GEMINI, GEMINI_SOCKETS),
        _ => unreachable!("validated standard channel"),
    };
    &table[..table.len() - if websocket { 0 } else { sockets }]
}

/// Replaces every client credential with the upstream one.
fn authorize(
    dialect: Dialect,
    headers: &mut HeaderMap,
    secret: &str,
    oauth: bool,
) -> Result<(), Failure> {
    for name in [
        "authorization",
        "x-api-key",
        "x-goog-api-key",
        "openai-organization",
        "openai-project",
        "cookie",
    ] {
        headers.remove(name);
    }
    let key_header = match dialect {
        Dialect::Claude => {
            headers
                .entry("anthropic-version")
                .or_insert(HeaderValue::from_static("2023-06-01"));
            Some("x-api-key")
        }
        Dialect::Gemini => Some("x-goog-api-key"),
        Dialect::OpenAi | Dialect::OpenAiChat | Dialect::OpenAiResponses => None,
    };
    let (name, value) = match key_header.filter(|_| !oauth) {
        Some(name) => (HeaderName::from_static(name), HeaderValue::from_str(secret)),
        None => (
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {secret}")),
        ),
    };
    let mut value = value.map_err(|_| Failure::Transport("invalid credential".into()))?;
    value.set_sensitive(true);
    headers.insert(name, value);
    Ok(())
}

/// Gemini clients may pass their gateway key as `?key=`.
fn private_query(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::Gemini => &["key"],
        _ => &[],
    }
}

pub(super) async fn prepare(
    target: &Target,
    request: &mut transport::Request,
    secret: &str,
    oauth: bool,
) -> Result<(), Failure> {
    let dialect = target.operation.dialect();
    authorize(dialect, &mut request.headers, secret, oauth)?;
    prepare_model(target, request).await
}

pub(super) async fn prepare_model(
    target: &Target,
    request: &mut transport::Request,
) -> Result<(), Failure> {
    let dialect = target.operation.dialect();
    model::path(target, &mut request.path);
    let private = private_query(dialect);
    model::query(&mut request.query, target.model.as_deref(), private)?;
    model::body(target, request).await
}

pub(super) fn handshake(
    target: &Target,
    request: &mut transport::Handshake,
    secret: &str,
    oauth: bool,
) -> Result<(), Failure> {
    let dialect = target.operation.dialect();
    authorize(dialect, &mut request.headers, secret, oauth)?;
    handshake_model(target, request)
}

pub(super) fn handshake_model(
    target: &Target,
    request: &mut transport::Handshake,
) -> Result<(), Failure> {
    let dialect = target.operation.dialect();
    let model = target.model.as_deref();
    model::query(&mut request.query, model, private_query(dialect))?;
    // OpenAI selects the model at upgrade time; Gemini Live uses its setup frame.
    if dialect != Dialect::Gemini
        && let Some(model) = model
        && !request.query.as_deref().is_some_and(|query| {
            form_urlencoded::parse(query.as_bytes()).any(|(name, _)| name == "model")
        })
    {
        let mut pairs = form_urlencoded::Serializer::new(request.query.take().unwrap_or_default());
        pairs.append_pair("model", model);
        request.query = Some(pairs.finish());
    }
    Ok(())
}
