//! Gemini resumable uploads. The gateway holds the chunks itself and sends one
//! multipart upload when the client finalizes. Nothing before that reaches the
//! upstream or the ledger.
//!
//! The start selects a real target and binds the session to its credential.
//! Sessions belong to the caller, live in the shared cache and hold at most
//! what the document limit allows for the final request.
mod session;

use super::{Runtime, exchange, now_ms};
use crate::{
    Error, Reply, Resource, Route, StateError,
    api::invalid,
    billing::Identity,
    channel::Failure,
    engine::{Target, routing},
    protocol::{Dialect, OperationKind},
    resource,
    transport::{Body, Request, Response},
};
use http::{
    HeaderMap, HeaderName, HeaderValue, Method, StatusCode,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, TRANSFER_ENCODING},
};
use session::{Phase, Record, Session, Stash};
use std::time::Duration;

/// Names the upload session in the reply to a start.
const UPLOAD_URL: HeaderName = HeaderName::from_static("x-goog-upload-url");
const PROTOCOL: HeaderName = HeaderName::from_static("x-goog-upload-protocol");
const COMMAND: HeaderName = HeaderName::from_static("x-goog-upload-command");
const OFFSET: HeaderName = HeaderName::from_static("x-goog-upload-offset");
const STATUS: HeaderName = HeaderName::from_static("x-goog-upload-status");
const RECEIVED: HeaderName = HeaderName::from_static("x-goog-upload-size-received");
const GRANULARITY: HeaderName = HeaderName::from_static("x-goog-upload-chunk-granularity");
const FILE_NAME: HeaderName = HeaderName::from_static("x-goog-upload-file-name");
const FILE_SIZE: HeaderName = HeaderName::from_static("x-goog-upload-header-content-length");
const FILE_TYPE: HeaderName = HeaderName::from_static("x-goog-upload-header-content-type");

const TTL: Duration = Duration::from_secs(3600);
/// The chunk size unit of Google. It bounds the number of stored parts.
const CHUNK: usize = 256 * 1024;
const METADATA_LIMIT: usize = 64 * 1024;

pub(super) enum Step {
    Reply(Reply),
    /// Needs a selected target.
    Start(Box<Start>),
    /// The request now carries the whole file.
    Finalize(Box<Finalize>),
}

pub(super) fn is_resumable(route: &Route, request: &Request) -> bool {
    route.operation.kind() == OperationKind::UploadFile
        && route.operation.dialect() == Dialect::Gemini
        && (request.headers.contains_key(COMMAND)
            || request
                .headers
                .get(PROTOCOL)
                .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"resumable"))
            || pairs(request).any(|(name, value)| {
                name == "upload_id"
                    || matches!(&*name, "upload_protocol" | "uploadType") && value == "resumable"
            }))
}

/// Handle everything that needs no upstream. A finalize also adds the
/// resource that pins its target.
pub(super) async fn receive(
    rt: &Runtime,
    access: &crate::engine::access::Access<'_>,
    resources: &mut Vec<Resource>,
    request: &mut Request,
) -> Result<Step, Error> {
    let token = pairs(request)
        .find(|(name, _)| name == "upload_id")
        .map(|(_, value)| value.into_owned());
    let session = if let Some(token) = token {
        let session = Session::load(rt, access.identity().namespace(), token).await?;
        access.held(
            &rt.router,
            Some(&session.record.provider),
            &session.record.credential,
        )?;
        Some(session)
    } else {
        None
    };
    if request.headers.contains_key(CONTENT_ENCODING) {
        return Err(invalid(
            "content-encoding",
            "not supported in a resumable upload",
        ));
    }
    let command = text(&request.headers, COMMAND)?
        .unwrap_or_default()
        .to_ascii_lowercase();
    let command: Vec<_> = command.split(',').map(str::trim).collect();
    let Some(mut session) = session else {
        if command != ["start"] {
            return Err(invalid(
                COMMAND.as_str(),
                "expected start, or the upload URL of a session",
            ));
        }
        return Start::read(rt, request)
            .await
            .map(|start| Step::Start(Box::new(start)));
    };
    let (upload, finalize) = match command.as_slice() {
        ["upload"] => (true, false),
        ["upload", "finalize"] => (true, true),
        ["finalize"] => (false, true),
        ["query"] => {
            let status = match session.record.phase {
                Phase::Active => "active",
                Phase::Finalizing => return Err(Error::State(StateError::Conflict)),
                Phase::Done { .. } => "final",
            };
            return Ok(Step::Reply(answer(status, session.record.received)));
        }
        ["cancel"] => {
            if !matches!(session.record.phase, Phase::Active) || !session.replace(None).await? {
                return Err(Error::State(StateError::Conflict));
            }
            drop(session.stash());
            let received = session.record.received;
            return Ok(Step::Reply(answer("cancelled", received)));
        }
        _ => return Err(invalid(COMMAND.as_str(), "unsupported upload command")),
    };
    match &session.record.phase {
        Phase::Active => {}
        // The reply to the finalize was lost. Repeat it without the upstream.
        Phase::Done { content_type, body } if finalize => {
            let mut headers = progress("final", session.record.received);
            if let Some(kind) = content_type.as_deref().and_then(|v| v.parse().ok()) {
                headers.insert(CONTENT_TYPE, kind);
            }
            let body = body.clone().into();
            return Ok(Step::Reply(respond(headers, body)));
        }
        _ => return Err(Error::State(StateError::Conflict)),
    }
    let offset = number(&request.headers, OFFSET)?;
    if offset.is_some_and(|offset| offset != session.record.received) || upload && offset.is_none()
    {
        let expected = format!("expected {}", session.record.received);
        return Err(invalid(OFFSET.as_str(), &expected));
    }
    let room = session.record.room(rt.config.document_limit);
    if !finalize {
        let body = std::mem::replace(&mut request.body, Body::Complete(Default::default()));
        session.append(body, room, CHUNK).await?;
        let received = session.record.received;
        return Ok(Step::Reply(answer("active", received)));
    }
    exchange::buffer(request, if upload { room } else { 0 }).await?;
    let Body::Complete(last) = &request.body else {
        return Err(Error::Unavailable);
    };
    let total = session.record.received + last.len();
    if session.record.size.is_some_and(|size| size != total) {
        return Err(Error::Resource(resource::Error::LengthMismatch));
    }
    let body = session.assemble(last).await?;
    prepare(request, &session.record, body)?;
    resources.push(Resource::File(session.token.clone()));
    Ok(Step::Finalize(Box::new(Finalize {
        session,
        total,
        claim: None,
    })))
}

/// One ordinary multipart upload, as if the client had sent it.
fn prepare(request: &mut Request, record: &Record, body: bytes::Bytes) -> Result<(), Error> {
    let names: Vec<_> = request
        .headers
        .keys()
        .filter(|name| name.as_str().starts_with("x-goog-upload-"))
        .cloned()
        .chain([CONTENT_LENGTH, TRANSFER_ENCODING])
        .collect();
    for name in names {
        request.headers.remove(name);
    }
    let kind = format!("multipart/related; boundary={}", record.boundary);
    let kind = HeaderValue::from_str(&kind).map_err(|_| Error::Unavailable)?;
    request.headers.insert(CONTENT_TYPE, kind);
    request
        .headers
        .insert(PROTOCOL, HeaderValue::from_static("multipart"));
    if let Some(name) = &record.file_name {
        let name = HeaderValue::from_bytes(name).map_err(|_| Error::Unavailable)?;
        request.headers.insert(FILE_NAME, name);
    }
    request.method = Method::POST;
    request.path.clone_from(&record.path);
    request.query.clone_from(&record.query);
    request.body = Body::Complete(body);
    Ok(())
}

/// A checked start. Its record has no target yet.
pub(super) struct Start(Record);

impl Start {
    async fn read(rt: &Runtime, request: &mut Request) -> Result<Self, Error> {
        exchange::buffer(request, METADATA_LIMIT).await?;
        let Body::Complete(bytes) = &request.body else {
            return Err(Error::Unavailable);
        };
        let metadata = match std::str::from_utf8(bytes).map(str::trim) {
            Ok("") => "{}",
            Ok(text) if serde_json::from_str::<crate::protocol::JsonObject>(text).is_ok() => text,
            _ => return Err(invalid("body", "expected a JSON object")),
        };
        let boundary = format!("gpmux-{}", random()?);
        let mut head = format!(
            "--{boundary}\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{metadata}\r\n--{boundary}\r\n"
        );
        if let Some(kind) = text(&request.headers, FILE_TYPE)? {
            head.push_str(&format!("Content-Type: {kind}\r\n"));
        }
        head.push_str("\r\n");
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.extend_pairs(
            pairs(request).filter(|(name, _)| !matches!(&**name, "upload_protocol" | "uploadType")),
        );
        let ttl = TTL.min(rt.config.resource_ttl);
        let mut record = Record {
            provider: String::new(),
            credential: String::new(),
            dialect: String::new(),
            path: request.path.clone(),
            query: Some(query.finish()).filter(|query| !query.is_empty()),
            file_name: request.headers.get(FILE_NAME).map(|v| v.as_bytes().into()),
            boundary,
            head,
            size: None,
            received: 0,
            parts: Vec::new(),
            slot: None,
            expires_at_ms: now_ms() + ttl.as_millis() as i64,
            phase: Phase::Active,
        };
        let size = number(&request.headers, FILE_SIZE)?;
        if size.is_some_and(|size| size > record.room(rt.config.document_limit)) {
            return Err(Error::Resource(resource::Error::TooLarge));
        }
        record.size = size;
        Ok(Self(record))
    }

    /// The binding lets the finalize reach the same credential through the
    /// ownership check that native resources use.
    pub async fn open(
        self,
        rt: &Runtime,
        identity: &Identity,
        target: Target,
    ) -> Result<Reply, Error> {
        let mut record = self.0;
        record.provider.clone_from(&target.provider);
        record.credential.clone_from(&target.credential_id);
        record.dialect = target.operation.dialect().as_str().into();
        let token = format!("gpmux-upload-{}", random()?);
        let base = rt
            .config
            .upload_base_url
            .as_ref()
            .map_or("", |u| u.as_str().trim_end_matches('/'));
        let path = record.path.trim_start_matches('/');
        let url = format!("{base}/{path}?upload_id={token}&upload_protocol=resumable");
        let url = HeaderValue::from_str(&url).map_err(|_| invalid("path", "invalid path"))?;
        let cache = rt.cache.as_ref();
        let resource = Resource::File(token.clone());
        let credential = &target.credential_id;
        routing::bind(cache, identity, &resource, credential, record.ttl()?).await?;
        session::create(cache, &identity.namespace(), &token, &record).await?;
        let mut headers = progress("active", 0);
        headers.insert(UPLOAD_URL, url);
        headers.insert(GRANULARITY, CHUNK.into());
        Ok(respond(headers, Default::default()))
    }
}

pub(super) struct Finalize {
    session: Session,
    total: usize,
    claim: Option<Claim>,
}

struct Claim {
    before: Record,
    stash: Stash,
}

impl Finalize {
    /// Only one request may send the file.
    pub async fn claim(&mut self) -> Result<(), Error> {
        let before = self.session.record.clone();
        let stash = self.session.stash();
        let claimed = Record {
            received: self.total,
            parts: Vec::new(),
            slot: None,
            phase: Phase::Finalizing,
            ..before.clone()
        };
        match self.session.replace(Some(claimed)).await {
            Ok(true) => self.claim = Some(Claim { before, stash }),
            Ok(false) => {
                stash.keep();
                return Err(Error::State(StateError::Conflict));
            }
            Err(error) => {
                stash.keep();
                return Err(error);
            }
        }
        Ok(())
    }

    /// Reopen the session if the upstream certainly stored nothing. After an
    /// unknown result it stays closed, or a retry could upload and bill twice.
    pub async fn conclude(
        mut self,
        rt: &Runtime,
        result: Result<Reply, Error>,
        sent: bool,
    ) -> Result<Reply, Error> {
        let Some(Claim { before, stash }) = self.claim.take() else {
            return result;
        };
        let refused = match &result {
            Ok(reply) => reply.response.status.is_client_error(),
            Err(Error::Upstream(Failure::Rejected(status))) => status.is_client_error(),
            Err(_) => !sent,
        };
        if refused {
            match self.session.replace(Some(before)).await {
                Ok(true) => stash.keep(),
                Ok(false) => {}
                // The reopened record may refer to the parts.
                Err(error) => {
                    stash.keep();
                    tracing::warn!(%error, "upload session not reopened");
                }
            }
            return result;
        }
        let mut reply = result?;
        let response = &mut reply.response;
        if !response.status.is_success() {
            return Ok(reply);
        }
        exchange::collect(response, rt.config.document_limit).await?;
        response.headers.extend(progress("final", self.total));
        if let Body::Complete(bytes) = &response.body
            && let Ok(body) = String::from_utf8(bytes.to_vec())
        {
            let kind = response.headers.get(CONTENT_TYPE);
            let done = Record {
                phase: Phase::Done {
                    content_type: kind.and_then(|v| v.to_str().ok()).map(Into::into),
                    body,
                },
                ..self.session.record.clone()
            };
            // The file exists, whether or not its reply can be repeated.
            if let Err(error) = self.session.replace(Some(done)).await {
                tracing::warn!(%error, "upload result not kept");
            }
        }
        Ok(reply)
    }
}

fn progress(status: &'static str, received: usize) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(STATUS, HeaderValue::from_static(status));
    headers.insert(RECEIVED, received.into());
    headers
}

fn answer(status: &'static str, received: usize) -> Reply {
    respond(progress(status, received), Default::default())
}

fn respond(headers: HeaderMap, body: bytes::Bytes) -> Reply {
    Reply {
        target: None,
        response: Response {
            status: StatusCode::OK,
            headers,
            body: Body::Complete(body),
        },
    }
}

fn pairs(request: &Request) -> form_urlencoded::Parse<'_> {
    form_urlencoded::parse(request.query.as_deref().unwrap_or_default().as_bytes())
}

fn text(headers: &HeaderMap, name: HeaderName) -> Result<Option<&str>, Error> {
    headers
        .get(&name)
        .map(|value| value.to_str().map(str::trim))
        .transpose()
        .map_err(|_| invalid(name.as_str(), "expected ASCII text"))
}

fn number(headers: &HeaderMap, name: HeaderName) -> Result<Option<usize>, Error> {
    text(headers, name.clone())?
        .map(str::parse)
        .transpose()
        .map_err(|_| invalid(name.as_str(), "expected a byte count"))
}

fn random() -> Result<String, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}
