mod credentials;
mod model;
mod wire;

pub use credentials::Credentials;

use crate::{
    Connection,
    channel::{Failure, Target},
    client::{self, ClientPool, ConnectionConfig, OutboundClient},
    config::{EndpointFactory, Provider},
    engine::{Capture, execution::Endpoint},
    management::ManagementError,
    protocol::Operation,
    transport::{Handshake, Request, Response},
};
use futures_util::future::BoxFuture;
use http::header::SEC_WEBSOCKET_PROTOCOL;
use serde::Deserialize;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    net::IpAddr,
    sync::Arc,
};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiApi {
    #[default]
    Both,
    Chat,
    Responses,
}

pub fn validate_channel(channel: &str, api: OpenAiApi) -> Result<(), &'static str> {
    match channel {
        "openai" => Ok(()),
        "claude" | "gemini" if api == OpenAiApi::Both => Ok(()),
        "claude" | "gemini" => Err("openai_api requires the openai channel"),
        _ => Err("channel must be openai, claude or gemini"),
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub base_url: String,
    pub openai_api: OpenAiApi,
    pub websocket: bool,
    pub token_url: Option<String>,
    pub credential_ids: Vec<String>,
}

pub struct Channels {
    credentials: Credentials,
    profiles: BTreeMap<String, Arc<Bound>>,
    clients: ClientPool,
}

fn trusted(raw: &str) -> Result<(), &'static str> {
    const INVALID: &str =
        "profile URL must be HTTPS (or loopback HTTP) without credentials, query or fragment";
    let uri: http::Uri = raw.parse().map_err(|_| INVALID)?;
    let authority = uri.authority().ok_or(INVALID)?;
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    let secure = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => loopback,
        _ => false,
    };
    if !secure
        || host.is_empty()
        || authority.as_str().contains('@')
        || uri.query().is_some()
        || raw.contains('#')
    {
        return Err(INVALID);
    }
    Ok(())
}

/// A validated profile: the only place its credentials may be sent.
struct Bound {
    base: String,
    openai_api: OpenAiApi,
    websocket: bool,
    token_url: Option<String>,
    credential_ids: HashSet<String>,
}

impl Channels {
    /// Each profile needs an explicit base URL and owns `credential_ids`, or the
    /// credential named after it. A credential belongs to one profile only.
    pub fn new(
        credentials: Credentials,
        profiles: BTreeMap<String, Profile>,
    ) -> Result<Self, &'static str> {
        let mut owned = HashSet::new();
        let mut bound = BTreeMap::new();
        for (name, profile) in profiles {
            trusted(&profile.base_url)?;
            if let Some(url) = &profile.token_url {
                trusted(url)?;
            }
            let base = profile.base_url.trim_end_matches('/');
            let base = base
                .strip_suffix("/v1beta")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base)
                .to_owned();
            let mut credential_ids: HashSet<String> = profile.credential_ids.into_iter().collect();
            if credential_ids.is_empty() {
                credential_ids.insert(name.clone());
            }
            if !credential_ids.iter().all(|id| owned.insert(id.clone())) {
                return Err("a credential is bound to more than one profile");
            }
            let profile = Bound {
                base,
                openai_api: profile.openai_api,
                websocket: profile.websocket,
                token_url: profile.token_url,
                credential_ids,
            };
            bound.insert(name, Arc::new(profile));
        }
        Ok(Self {
            credentials,
            profiles: bound,
            clients: ClientPool::default(),
        })
    }
}

impl EndpointFactory for Channels {
    fn build<'a>(
        &'a self,
        provider: &'a Provider,
    ) -> BoxFuture<'a, Result<Arc<dyn Endpoint>, ManagementError>> {
        Box::pin(async move {
            let invalid = |field: &str, reason: &str| ManagementError::InvalidField {
                field: format!("providers.{}.{field}", provider.id),
                reason: reason.to_owned(),
            };
            let channel = provider.channel.as_str();
            let name = provider
                .profile
                .as_ref()
                .ok_or_else(|| invalid("profile", "a profile is required"))?;
            let profile = self
                .profiles
                .get(name)
                .ok_or_else(|| invalid("profile", "unknown profile"))?;
            validate_channel(channel, profile.openai_api).map_err(|e| invalid("channel", e))?;
            if provider.credentials.is_empty() {
                return Err(invalid(
                    "credentials",
                    "at least one credential is required",
                ));
            }
            if !provider
                .credentials
                .iter()
                .all(|credential| profile.credential_ids.contains(&credential.id))
            {
                return Err(invalid(
                    "credentials",
                    "credential is not permitted for this profile",
                ));
            }
            let config = ConnectionConfig {
                redirect_max_hops: 0,
                ..ConnectionConfig::default()
            };
            let client: Arc<dyn OutboundClient> = self
                .clients
                .get(&config)
                .await
                .map_err(|_| ManagementError::Unavailable)?;
            let socket: Option<Arc<dyn OutboundClient>> =
                if profile.websocket && channel != "claude" {
                    let socket = self.clients.get_websocket(&config).await;
                    Some(socket.map_err(|_| ManagementError::Unavailable)?)
                } else {
                    None
                };
            let endpoint: Arc<dyn Endpoint> = Arc::new(Standard {
                operations: wire::operations(channel, socket.is_some(), profile.openai_api),
                auth: Auth {
                    credentials: self.credentials.clone(),
                    profile: profile.clone(),
                },
                client,
                socket,
            });
            Ok(endpoint)
        })
    }
}

#[derive(Clone)]
struct Auth {
    credentials: Credentials,
    profile: Arc<Bound>,
}

impl Auth {
    async fn resolve(&self, credential_id: &str) -> Result<(String, bool), Failure> {
        if !self.profile.credential_ids.contains(credential_id) {
            return Err(Failure::Transport("credential not permitted".into()));
        }
        self.credentials
            .resolve(credential_id, self.profile.token_url.as_deref())
            .await
            .map_err(|_| Failure::Transport("credential unavailable".into()))
    }
}

struct Standard {
    operations: Cow<'static, [Operation]>,
    auth: Auth,
    client: Arc<dyn OutboundClient>,
    socket: Option<Arc<dyn OutboundClient>>,
}

impl Endpoint for Standard {
    fn operations(&self, _: Option<&str>) -> &[Operation] {
        &self.operations
    }

    fn prepare(
        &self,
        target: &Target,
        mut request: Request,
        log: Option<Capture>,
    ) -> Result<BoxFuture<'static, Result<Response, Failure>>, Failure> {
        let (auth, client, target) = (self.auth.clone(), self.client.clone(), target.clone());
        Ok(Box::pin(async move {
            let (secret, oauth) = auth.resolve(&target.credential_id).await?;
            wire::prepare(&target, &mut request, &secret, oauth).await?;
            let base = &auth.profile.base;
            if let Some(c) = &log {
                c.request(base, &mut request);
            }
            match client.send(base, request).await {
                Ok(mut response) => {
                    detect_events(target.operation, &mut response).await;

                    if let Some(c) = log {
                        c.response(&mut response);
                    }
                    Ok(response)
                }
                Err(e) => {
                    if let Some(c) = log {
                        c.fail(&e);
                    }
                    Err(Failure::Transport("upstream request failed".into()))
                }
            }
        }))
    }

    fn supports_socket(&self) -> bool {
        self.socket.is_some()
    }

    fn handshake(
        &self,
        target: &Target,
        mut request: Handshake,
        log: Option<Capture>,
    ) -> Result<BoxFuture<'static, Result<Connection, Failure>>, Failure> {
        let client = self
            .socket
            .clone()
            .ok_or_else(|| Failure::InvalidResponse("websocket unavailable".into()))?;
        let (auth, target) = (self.auth.clone(), target.clone());
        Ok(Box::pin(async move {
            let (secret, oauth) = auth.resolve(&target.credential_id).await?;
            wire::handshake(&target, &mut request, &secret, oauth)?;
            let base = &auth.profile.base;
            if let Some(c) = &log {
                c.request_head(base, &request);
            }
            let ws_base = match base.strip_prefix("https://") {
                Some(rest) => format!("wss://{rest}"),
                None => match base.strip_prefix("http://") {
                    Some(rest) => format!("ws://{rest}"),
                    None => base.clone(),
                },
            };
            match client.connect(&ws_base, request).await {
                Ok(client::Connection::Connected { handshake, socket }) => {
                    let socket = if let Some(c) = log {
                        c.response_head(&handshake);
                        c.socket(socket)
                    } else {
                        socket
                    };
                    let subprotocol = handshake
                        .headers
                        .get(SEC_WEBSOCKET_PROTOCOL)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    Ok(Connection {
                        target: Some(target),
                        subprotocol,
                        socket,
                    })
                }
                Ok(client::Connection::Rejected(mut response)) => {
                    if let Some(c) = log {
                        c.response(&mut response);
                    }
                    Err(Failure::Rejected(response.status))
                }
                Err(e) => {
                    if let Some(c) = log {
                        c.fail(&e);
                    }
                    Err(Failure::Transport("upstream websocket failed".into()))
                }
            }
        }))
    }
}

async fn detect_events(operation: Operation, response: &mut Response) {
    use crate::protocol::HttpOperation;
    use crate::protocol::operation::openai::Responses;
    use crate::transport::Body;
    use futures_util::StreamExt;
    use futures_util::stream;
    use http::header;
    use std::mem;

    if response.headers.contains_key(header::CONTENT_ENCODING)
        || !response.status.is_success()
        || operation != Responses::OPERATION
    {
        return;
    }
    // Some Responses gateways label SSE as plain text. Require an event
    // prefix before changing the type, and leave explicit JSON alone.
    if let Some(value) = response.headers.get(header::CONTENT_TYPE) {
        let mime = value
            .as_bytes()
            .split(|&b| b == b';')
            .next()
            .unwrap_or_default();
        if !mime.trim_ascii().eq_ignore_ascii_case(b"text/plain") {
            return;
        }
    }
    let Body::Stream(ref mut incoming) = response.body else {
        return;
    };
    let orig = mem::replace(incoming, Box::pin(stream::empty()));
    let mut chunks: Vec<Result<bytes::Bytes, crate::transport::StreamError>> = Vec::new();
    let mut peeked = bytes::BytesMut::new();
    let mut is_sse = false;
    let mut rest = orig.fuse();
    while chunks.len() < 12 && peeked.len() < 32 {
        match rest.next().await {
            None => break,
            Some(Err(e)) => {
                chunks.push(Err(e));
                break;
            }
            Some(Ok(b)) => {
                let take = b.len().min(32 - peeked.len());
                peeked.extend_from_slice(&b[..take]);
                chunks.push(Ok(b));
                let trimmed = peeked.trim_ascii_start();
                const FIELDS: [&[u8]; 5] = [b"data:", b"event:", b"id:", b"retry:", b":"];
                if FIELDS.iter().any(|field| trimmed.starts_with(field)) {
                    is_sse = true;
                    break;
                }
                // Stop once no event field can match, so JSON is not held back.
                if !FIELDS.iter().any(|field| field.starts_with(trimmed)) {
                    break;
                }
            }
        }
    }
    let chain = Box::pin(stream::iter(chunks).chain(rest));
    response.body = Body::Stream(chain);
    if is_sse {
        response.headers.insert(
            header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
    }
}
