//! Only inspect selectors needed before dispatch. The gateway resolves
//! conversation history and file references in their original protocol.
use super::{Limits, errors::Failure};
use crate::wire;
use axum::{
    body::{Body, Bytes},
    http::{Method, header, request::Parts},
};
use gyrcora::{
    Resource, Route,
    convert::codec::collect,
    protocol::{Dialect, Operation, OperationKind as Kind, Transport},
    transport::{self, Handshake, StreamError},
    wire::openai::realtime::RealtimeRoute,
};
use serde::Deserialize;
use std::convert::Infallible;

pub(super) fn route(operation: Operation, parts: &Parts) -> Result<Route, Failure> {
    let session = parts
        .headers
        .get("x-gyrcora-session-id")
        .map(|s| s.to_str().map(str::to_owned))
        .transpose()
        .map_err(|_| Failure::bad("invalid session identifier"))?;
    let mut route = Route {
        operation,
        model: None,
        session,
        resources: Vec::new(),
    };
    let path = parts.uri.path();
    let last = path.rsplit('/').next().unwrap_or_default();
    let named = path.split_once("/models/").map_or("", |(_, name)| name);
    if operation.transport() == Transport::WebSocket {
        let mut call = None;
        for (name, value) in
            form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
        {
            let slot = match name.as_ref() {
                "model" => &mut route.model,
                "call_id" if operation.kind() == Kind::ConnectRealtime => &mut call,
                _ => continue,
            };
            if value.is_empty() || slot.replace(value.into_owned()).is_some() {
                return Err(Failure::bad("empty or repeated WebSocket selector"));
            }
        }
        if let Some(id) = call {
            plain(&id)?;
            route.resources.push(Resource::RealtimeCall(id));
        }
    }
    match operation.kind() {
        Kind::GetModel => route.model = Some(model(named)?),
        Kind::GenerateContent
        | Kind::CountTokens
        | Kind::CreateEmbedding
        | Kind::BatchEmbedContents
        | Kind::CreateVideo
            if operation.dialect() == Dialect::Gemini =>
        {
            let (name, _) = named
                .rsplit_once(':')
                .ok_or(Failure::bad("missing model method"))?;
            route.model = Some(model(name)?);
        }
        Kind::RetrieveFile | Kind::DeleteFile | Kind::RetrieveFileContent => {
            let id = gyrcora::convert::media::file_path(path)
                .map_err(|_| Failure::bad("invalid file ID"))?;
            plain(&id)?;
            route.resources.push(Resource::File(id));
        }
        Kind::GetVoice | Kind::DeleteVoice => route.resources.push(Resource::Voice(id(last)?)),
        Kind::RetrieveVideo if operation.dialect() == Dialect::Gemini => {
            let job = path.trim_start_matches("/v1beta/");
            for segment in job.split('/') {
                plain(segment)?;
            }
            route.resources.push(Resource::Job(job.to_owned()));
        }
        Kind::RetrieveVideo | Kind::DeleteVideo | Kind::DownloadVideoContent => {
            let job = path
                .trim_start_matches("/v1/videos/")
                .split('/')
                .next()
                .unwrap_or_default();
            route.resources.push(Resource::Job(id(job)?));
        }
        Kind::ConnectRealtime
        | Kind::ConnectLive
        | Kind::HangupRealtimeCall
        | Kind::HangupLiveSession
            if operation.dialect() == Dialect::OpenAi =>
        {
            use RealtimeRoute::*;
            let realtime = RealtimeRoute::from_request(&parts.method, path)
                .ok_or(Failure::bad("invalid realtime path"))?;
            let resource = match realtime {
                Live { call_id } => call_id,
                LiveSession { session_id } => session_id,
                HangupCall { call_id } => Some(call_id),
                HangupLiveSession { session_id } => Some(session_id),
                _ => None,
            };
            if let Some(value) = resource {
                if !route.resources.is_empty() {
                    return Err(Failure::bad("call ID specified in both path and query"));
                }
                route.resources.push(Resource::RealtimeCall(id(value)?));
            }
        }
        // Response, interaction and conversation IDs can belong to a local
        // record. The engine's control::path resolves them before scheduling.
        _ => {}
    }
    Ok(route)
}

fn model(raw: &str) -> Result<String, Failure> {
    let name = percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| Failure::bad("invalid model encoding"))?;
    if name.split('/').any(|p| matches!(p, "" | "." | "..")) {
        return Err(Failure::bad("invalid model name"));
    }
    Ok(name.into_owned())
}

fn plain(segment: &str) -> Result<(), Failure> {
    if matches!(segment, "" | "." | "..") || segment.contains(['/', '\\', '%', '?', '#']) {
        return Err(Failure::bad("invalid resource identifier"));
    }
    Ok(())
}

fn id(raw: &str) -> Result<String, Failure> {
    let decoded = percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| Failure::bad("invalid resource encoding"))?;
    plain(&decoded)?;
    Ok(decoded.into_owned())
}

pub(super) async fn body(
    route: &mut Route,
    head: &Handshake,
    body: Body,
    limits: &Limits,
) -> Result<transport::Body, Failure> {
    let kind = route.operation.kind();
    if kind == Kind::UploadFile {
        let (_, limit, _) = limits.current();
        let length = head.headers.get(header::CONTENT_LENGTH);
        if length
            .and_then(|value| value.to_str().ok()?.parse::<usize>().ok())
            .is_some_and(|length| length > limit)
        {
            return Err(Failure::upload());
        }
        return Ok(wire::limited(body, limit));
    }
    if head.method != Method::POST {
        return Ok(transport::Body::Complete(Bytes::new()));
    }
    if head.headers.contains_key(header::CONTENT_ENCODING) {
        return Err(Failure::bad("expected an uncompressed request"));
    }
    let (limit, _, deadline) = limits.current();
    let read = collect(wire::incoming(body), limit);
    let bytes = tokio::time::timeout(deadline, read)
        .await
        .map_err(|_| Failure::timeout())?
        .map_err(|e| match e {
            StreamError::Processing(_) => Failure::large(),
            _ => Failure::bad("could not read request body"),
        })?;
    // Control operations have their own body types. Gemini model RPCs
    // already supplied the product in the path.
    if route.model.is_none()
        && !matches!(
            kind,
            Kind::CreateConversation
                | Kind::UpdateConversation
                | Kind::CreateConversationItems
                | Kind::CancelInteraction
                | Kind::CancelResponse
                | Kind::HangupLiveSession
                | Kind::HangupRealtimeCall
        )
    {
        route.model = selector(route.operation, head, &bytes).await?;
    }
    if route.model.as_deref() == Some("") {
        return Err(Failure::bad("empty model name"));
    }
    if route.model.is_none()
        && matches!(
            kind,
            Kind::GenerateContent
                | Kind::CreateEmbedding
                | Kind::CreateSpeech
                | Kind::CreateTranscription
                | Kind::CreateTranslation
                | Kind::CreateDecision
                | Kind::Rerank
                | Kind::WebSearch
                | Kind::SummarizeMemory
                | Kind::CreateLiveSession
        )
    {
        return Err(Failure::bad("model is required"));
    }
    Ok(transport::Body::Complete(bytes))
}

#[derive(Deserialize)]
struct Model {
    model: Option<String>,
}

fn json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(bytes).map_err(|_| Failure::bad("invalid JSON routing fields"))
}

async fn selector(
    operation: Operation,
    head: &Handshake,
    bytes: &Bytes,
) -> Result<Option<String>, Failure> {
    let kind = operation.kind();
    let content_type = head
        .headers
        .get(header::CONTENT_TYPE)
        .map(|value| {
            value
                .to_str()
                .map_err(|_| Failure::bad("invalid content type"))
        })
        .transpose()?
        .unwrap_or("application/json");
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    if mime.eq_ignore_ascii_case("multipart/form-data") {
        if !matches!(
            kind,
            Kind::EditImage
                | Kind::CreateVideo
                | Kind::CreateVoice
                | Kind::CreateTranscription
                | Kind::CreateTranslation
                | Kind::CreateRealtimeCall
                | Kind::CreateLiveCall
        ) {
            return Err(Failure::bad("unexpected multipart body"));
        }
        return form(kind, content_type, bytes).await;
    }
    if !mime.eq_ignore_ascii_case("application/json") && !mime.ends_with("+json") {
        return Err(Failure::bad("expected a JSON request"));
    }
    match kind {
        Kind::CreateVoice if operation.dialect() == Dialect::Gemini => {
            #[derive(Deserialize)]
            struct Create {
                voice: Model,
            }
            Ok(json::<Create>(bytes)?.voice.model)
        }
        Kind::CreateInteraction => {
            #[derive(Deserialize)]
            struct Interaction {
                model: Option<String>,
                agent: Option<String>,
            }
            let input: Interaction = json(bytes)?;
            Ok(input.model.or(input.agent))
        }
        Kind::CreateLiveSession
        | Kind::CreateRealtimeClientSecret
        | Kind::CreateRealtimeTranslationClientSecret => {
            #[derive(Deserialize)]
            struct Setup {
                session: Option<Model>,
            }
            Ok(json::<Setup>(bytes)?.session.and_then(|s| s.model))
        }
        _ => Ok(json::<Model>(bytes)?.model),
    }
}

async fn form(kind: Kind, content_type: &str, bytes: &Bytes) -> Result<Option<String>, Failure> {
    let session = matches!(kind, Kind::CreateRealtimeCall | Kind::CreateLiveCall);
    let selector = if session { "session" } else { "model" };
    let invalid = |_| Failure::bad("invalid multipart request");
    let boundary = multer::parse_boundary(content_type).map_err(invalid)?;
    let stream = futures_util::stream::iter([Ok::<_, Infallible>(bytes.clone())]);
    let mut form = multer::Multipart::new(stream, boundary);
    let mut value = None;
    while let Some(field) = form.next_field().await.map_err(invalid)? {
        if field.name() == Some(selector) {
            if value.is_some() {
                return Err(Failure::bad("duplicate multipart selector"));
            }
            value = Some(field.bytes().await.map_err(invalid)?);
        }
    }
    let Some(value) = value else { return Ok(None) };
    if session {
        Ok(json::<Model>(&value)?.model)
    } else {
        let model =
            std::str::from_utf8(&value).map_err(|_| Failure::bad("invalid model encoding"))?;
        Ok(Some(model.to_owned()))
    }
}
