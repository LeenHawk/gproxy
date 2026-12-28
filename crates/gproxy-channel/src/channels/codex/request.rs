//! HTTP and WebSocket operations, request shaping and turn state.

use super::common::{invalid_config, invalid_request};
use super::headers::{Account, account, backend_headers, base_urls};
use super::identity::{Identity, RequestKind};
use super::sampling;
use super::{
    CLI_HEADERS, Codex, CodexConfig, ID, default_connection, identity, models, realtime, shape, sse,
};
use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, ChannelServices, HOST_CONFIG_KEYS,
    HeaderAllowlist, OperationContext, PrepareContext, QuotaHeaders, QuotaModel, QuotaQuery,
    QuotaReset,
};
use crate::channels::shared::cache;
use crate::channels::shared::services_common::unix_now_ms;
use futures_util::{SinkExt, StreamExt};
use gproxy_client::ConnectionConfig;
use gproxy_protocol::capability::{
    CapabilityError, CapabilityErrorKind, CapabilityErrorStage, StateWrite, UpstreamConnection,
    Version,
};
use gproxy_protocol::connection::{Bytes, TransportError, WebSocket};
use gproxy_protocol::{Dialect, HttpBody, Operation, OperationKey, WireRequest, WireResponse};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, CredentialRefresh, LoginMode, OAuthAuthorizationCode,
    OAuthDeviceCode, ProviderView, UpstreamError, UpstreamFuture, UpstreamKind, UpstreamState,
};
use http::{HeaderMap, HeaderName, HeaderValue, header};

const RESPONSES_WS_BETA: &str = "responses_websockets=2026-02-06";

/// The backend path for an operation; the client's native path is not
/// trusted because the Codex backend mounts Responses under its own prefix.
fn operation_path(operation: Operation) -> Result<&'static str, UpstreamError> {
    Ok(match operation {
        Operation::GenerateContent | Operation::StreamGenerateContent => "/responses",
        Operation::CompactContent => "/responses/compact",
        Operation::CreateImage => "/images/generations",
        Operation::EditImage => "/images/edits",
        Operation::SummarizeMemory => "/memories/trace_summarize",
        Operation::CreateRealtimeCall => "/realtime/calls",
        Operation::WebSearch => "/alpha/search",
        other => {
            return Err(UpstreamError::UnsupportedOperation(
                gproxy_protocol::OperationKey {
                    operation: other,
                    dialect: Dialect::OpenAi,
                },
            ));
        }
    })
}

/// The Responses operations that carry the CLI's identity and whose replies
/// may carry a turn-state token.
fn request_kind(operation: Operation) -> Option<RequestKind> {
    match operation {
        Operation::GenerateContent | Operation::StreamGenerateContent => Some(RequestKind::Turn),
        Operation::CompactContent => Some(RequestKind::Compaction),
        _ => None,
    }
}

/// A client that sends its own turn metadata is a real Codex session
/// managing its own thread and turn state. Device/account identity is still
/// replaced with the selected upstream credential's identity.
fn client_managed(headers: &HeaderMap, body: Option<&[u8]>) -> bool {
    headers.contains_key("x-codex-turn-metadata") || body.is_some_and(identity::has_turn_metadata)
}

/// Whether the outgoing request asks the backend to leave the echoed tool
/// catalog out of response objects.
fn excludes_tools(headers: &HeaderMap) -> bool {
    headers
        .get("x-codex-exclude")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(',').any(|field| field.trim() == "tools"))
}

/// The `tools` array of a Responses body, empty when it declares none.
fn sent_tools(body: &[u8]) -> serde_json::Value {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|mut body| body.get_mut("tools").map(serde_json::Value::take))
        .filter(serde_json::Value::is_array)
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()))
}

/// The CLI sends `x-codex-routing-hint` on turns only, never for the
/// Guardian reviewer, built from the model and tier it sends. Ours comes
/// from the final body, so a client's hint naming its own model or `fast`
/// is replaced; without a synthesized identity or a client hint, none is
/// added.
fn routing_hint(headers: &mut HeaderMap, synthesized: bool, operation: Operation, body: &[u8]) {
    const NAME: HeaderName = HeaderName::from_static("x-codex-routing-hint");
    let turn = matches!(
        operation,
        Operation::GenerateContent | Operation::StreamGenerateContent
    );
    let reviewer = headers
        .get("x-codex-guardian")
        .is_some_and(|v| v == "reviewer");
    if !(synthesized || headers.contains_key(&NAME)) {
        return;
    }
    headers.remove(&NAME);
    if turn
        && !reviewer
        && let Some(hint) = shape::routing_hint(body)
        && let Ok(value) = HeaderValue::from_str(&hint)
    {
        headers.insert(NAME, value);
    }
}

fn client_header(headers: &HeaderMap, name: &'static str) -> Option<String> {
    headers
        .get(name)?
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn expires_in(ttl_ms: i64) -> std::time::SystemTime {
    std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis(u64::try_from(unix_now_ms() + ttl_ms).unwrap_or(0))
}

/// The state versions an identity was read against; the writes after the
/// call expect them, so a concurrent call in the same thread loses cleanly.
struct Remembered {
    window: Option<Version>,
    turn_state: Option<Version>,
}

impl Codex {
    async fn installation_id(&self, state: &dyn UpstreamState, account: &Account<'_>) -> String {
        let entry = state.get(identity::INSTALLATION_KEY).await.ok().flatten();
        let persisted = entry
            .as_ref()
            .and_then(|entry| std::str::from_utf8(&entry.payload).ok())
            .filter(|value| identity::is_uuid(value));
        let account_key =
            identity::account_key(account.account_id.as_deref(), account.access_token);
        let derived = identity::installation_id(&account_key);
        // An account id identifies the installation deterministically. With
        // only a token, retain the persisted id across token rotation.
        if let Some(id) = persisted
            && (account.account_id.is_none() || id == derived)
        {
            return id.to_owned();
        }
        let _ = state
            .compare_exchange(
                identity::INSTALLATION_KEY,
                entry.map(|entry| entry.version),
                Some(StateWrite {
                    payload: Bytes::copy_from_slice(derived.as_bytes()),
                    expires_at: None,
                }),
            )
            .await;
        derived
    }

    /// The identity of a request that is not a CLI's own: the client's
    /// `session-id` and `thread-id` when it sent them, everything else
    /// derived from the account and the body; the installation id, window
    /// number and turn state come from channel state. A host without state
    /// gets a fresh window 0 and no turn state every call.
    async fn identity(
        &self,
        state: &dyn UpstreamState,
        account: &Account<'_>,
        headers: &HeaderMap,
        body: Option<&[u8]>,
        kind: Option<RequestKind>,
        streaming: bool,
    ) -> (Identity, Remembered) {
        let facts = body
            .map(identity::body_facts)
            .unwrap_or_else(|| identity::body_facts(b""));
        let account_key =
            identity::account_key(account.account_id.as_deref(), account.access_token);
        let session_id = client_header(headers, "session-id")
            .or_else(|| client_header(headers, "thread-id"))
            .unwrap_or_else(|| identity::session_id(&account_key, &facts.session_key));
        let thread_id = client_header(headers, "thread-id").unwrap_or_else(|| session_id.clone());
        let turn_id = identity::turn_id(&session_id, facts.user_text_turns);

        let installation_id = self.installation_id(state, account).await;

        let window = state
            .get(&identity::window_key(&thread_id))
            .await
            .ok()
            .flatten();
        let window_number = window
            .as_ref()
            .and_then(|entry| std::str::from_utf8(&entry.payload).ok()?.parse().ok())
            .unwrap_or(0);
        let turn_state = match kind {
            Some(_) => state
                .get(&identity::turn_state_key(&thread_id, &turn_id))
                .await
                .ok()
                .flatten(),
            None => None,
        };
        let token = turn_state
            .as_ref()
            .and_then(|entry| String::from_utf8(entry.payload.to_vec()).ok())
            .filter(|value| !value.is_empty());
        (
            Identity {
                session_id,
                thread_id,
                turn_id,
                installation_id,
                window_number,
                turn_state: token,
                kind,
                streaming,
            },
            Remembered {
                window: window.map(|entry| entry.version),
                turn_state: turn_state.map(|entry| entry.version),
            },
        )
    }

    /// After a successful Responses call: keep the backend's turn-state
    /// token for the rest of the turn, and open the next window after a
    /// compaction. Losing a CAS race, or a host without state, only loses
    /// one replay.
    async fn remember(
        &self,
        state: &dyn UpstreamState,
        identity: &Identity,
        remembered: Remembered,
        response: &HeaderMap,
    ) {
        if let Some(token) = client_header(response, "x-codex-turn-state")
            && identity.turn_state.as_deref() != Some(token.as_str())
        {
            let _ = state
                .compare_exchange(
                    &identity::turn_state_key(&identity.thread_id, &identity.turn_id),
                    remembered.turn_state,
                    Some(StateWrite {
                        payload: Bytes::from(token),
                        expires_at: Some(expires_in(identity::TURN_STATE_TTL_MS)),
                    }),
                )
                .await;
        }
        if identity.kind == Some(RequestKind::Compaction) {
            let next = identity.window_number.saturating_add(1).to_string();
            let _ = state
                .compare_exchange(
                    &identity::window_key(&identity.thread_id),
                    remembered.window,
                    Some(StateWrite {
                        payload: Bytes::from(next),
                        expires_at: Some(expires_in(identity::WINDOW_TTL_MS)),
                    }),
                )
                .await;
        }
    }

    /// The HTTP Responses path with the identity read before the call and
    /// the turn state and window written after it (as `claudecode` does
    /// with its previous request id).
    async fn responses_http(
        &self,
        operation: Operation,
        ctx: OperationContext<'_>,
    ) -> Result<WireResponse<HttpBody>, UpstreamError> {
        let config = CodexConfig::from_view(ctx.provider)?;
        let OperationContext {
            provider,
            credential,
            dialect,
            mut request,
            client,
            state,
            endpoint_override,
            ..
        } = ctx;
        // Responses payloads are JSON even when the transport supplies them
        // in chunks. Read them before deciding who owns the turn metadata.
        if matches!(request.body, HttpBody::Stream(_)) {
            let body = std::mem::replace(&mut request.body, HttpBody::Bytes(Bytes::new()));
            if let HttpBody::Stream(mut stream) = body {
                let mut bytes = Vec::new();
                while let Some(chunk) = stream.next().await {
                    bytes.extend_from_slice(&chunk.map_err(|error| {
                        UpstreamError::Transport(CapabilityError::with_source(
                            CapabilityErrorKind::Transport,
                            CapabilityErrorStage::BodyTransfer,
                            "Codex request body read failed",
                            error,
                        ))
                    })?);
                }
                request.body = HttpBody::Bytes(Bytes::from(bytes));
            }
        }
        let account = account(&credential)?;
        let body = match &request.body {
            HttpBody::Bytes(bytes) => Some(bytes.as_ref()),
            HttpBody::Stream(_) => None,
        };
        let resolved = if config.synthesize_cli_identity && !client_managed(&request.headers, body)
        {
            Some(
                self.identity(
                    state.as_ref(),
                    &account,
                    &request.headers,
                    body,
                    request_kind(operation),
                    operation == Operation::StreamGenerateContent,
                )
                .await,
            )
        } else {
            None
        };
        let installation_id = match &resolved {
            Some((identity, _)) => identity.installation_id.clone(),
            None => self.installation_id(state.as_ref(), &account).await,
        };
        let (mut prepared, aliases) = self.prepare_with(
            PrepareContext {
                provider,
                credential,
                operation: OperationKey { operation, dialect },
                request,
                endpoint_override,
            },
            resolved.as_ref().map(|(identity, _)| identity),
            Some(&installation_id),
        )?;
        let step = if request_kind(operation) == Some(RequestKind::Turn) {
            sampling::request(
                state.as_ref(),
                &mut prepared,
                resolved.as_ref().map(|(identity, _)| identity),
                &config.originator,
            )
            .await
        } else {
            None
        };
        let mut response = client.send(prepared).await?;
        super::retry::advise_http(&mut response).await;
        if let Some(key) = step
            && response.status.is_success()
        {
            response.body = sampling::remember(state.clone(), key, response.body).await;
        }
        if let Some((identity, remembered)) = resolved
            && response.status.is_success()
        {
            self.remember(state.as_ref(), &identity, remembered, &response.headers)
                .await;
        }
        if response.status.is_success()
            && (aliases.is_some() && matches!(response.body, HttpBody::Stream(_))
                || response
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|h| h.to_str().ok())
                    .is_some_and(|mime| {
                        mime.split(';').next().is_some_and(|mime| {
                            mime.trim().eq_ignore_ascii_case("text/event-stream")
                        })
                    }))
        {
            response.headers.remove(header::CONTENT_LENGTH);
            response.body = sse::advise(
                response.body,
                response.headers.get(header::RETRY_AFTER).cloned(),
            );
            if let Some(aliases) = aliases {
                response.body = sse::normalize(response.body, aliases);
            }
        }
        Ok(response)
    }

    /// The WebSocket handshake carries the session, thread, installation and
    /// window as the CLI's `build_websocket_headers` does, but no turn
    /// metadata: the turn lives in request frames. Their device/account
    /// projections are rewritten without changing thread or turn state.
    async fn responses_websocket(
        &self,
        operation: Operation,
        ctx: OperationContext<'_, ()>,
    ) -> Result<UpstreamConnection, UpstreamError> {
        let config = CodexConfig::from_view(ctx.provider)?;
        let OperationContext {
            provider,
            credential,
            dialect,
            request,
            client,
            state,
            endpoint_override,
            ..
        } = ctx;
        let account = account(&credential)?;
        let resolved = if config.synthesize_cli_identity && !client_managed(&request.headers, None)
        {
            Some(
                self.identity(
                    state.as_ref(),
                    &account,
                    &request.headers,
                    None,
                    None,
                    false,
                )
                .await,
            )
        } else {
            None
        };
        let installation_id = match &resolved {
            Some((identity, _)) => identity.installation_id.clone(),
            None => self.installation_id(state.as_ref(), &account).await,
        };
        let account_identity = identity::AccountIdentity::new(
            &account,
            Some(&installation_id),
            &config.originator,
        );
        let (builder, _) = self.build(
            PrepareContext {
                provider,
                credential,
                operation: OperationKey { operation, dialect },
                request,
                endpoint_override,
            },
            true,
            resolved.as_ref().map(|(identity, _)| identity),
            Some(&installation_id),
        )?;
        let request = builder
            .body(())
            .map_err(|error| invalid_config(error.to_string()))?;
        let steps = sampling::Socket::new(state, request.uri());
        Ok(match client.connect(request).await? {
            UpstreamConnection::Connected { handshake, socket } => {
                let sent = steps.clone();
                let outgoing = socket.outgoing.with(move |frame| {
                    let frame = account_identity.frame(shape::priority_tier_frame(frame));
                    let sent = sent.clone();
                    async move {
                        match frame {
                            Ok(frame) => Ok(sent.outgoing(frame).await),
                            Err(error) => Err(Box::new(error) as TransportError),
                        }
                    }
                });
                UpstreamConnection::Connected {
                    handshake,
                    socket: WebSocket {
                        incoming: Box::pin(socket.incoming.then(move |result| {
                            let steps = steps.clone();
                            async move {
                                if let Ok(frame) = &result {
                                    steps.incoming(frame).await;
                                }
                                result.map(super::retry::frame)
                            }
                        })),
                        outgoing: Box::pin(outgoing),
                    },
                }
            }
            UpstreamConnection::Rejected(mut response) => {
                super::retry::advise_http(&mut response).await;
                UpstreamConnection::Rejected(response)
            }
        })
    }

    fn prepare_with(
        &self,
        ctx: PrepareContext<'_>,
        identity: Option<&Identity>,
        installation_id: Option<&str>,
    ) -> Result<(http::Request<HttpBody>, Option<shape::tools::Aliases>), UpstreamError> {
        let mut ctx = ctx;
        if ctx.operation.operation == Operation::CreateRealtimeCall {
            realtime::prepare_buffered(&mut ctx)?;
        }
        let source_body = match &ctx.request.body {
            HttpBody::Bytes(bytes) => Some(bytes.as_ref()),
            _ => None,
        };
        let shape = !client_managed(&ctx.request.headers, source_body)
            && matches!(
                ctx.operation.operation,
                Operation::GenerateContent | Operation::StreamGenerateContent
            );
        let operation = ctx.operation.operation;
        let responses = request_kind(operation).is_some();
        let account_identity = identity::AccountIdentity::new(
            &account(&ctx.credential)?,
            installation_id,
            &CodexConfig::from_view(ctx.provider)?.originator,
        );
        let (mut builder, request) = self.build(ctx, false, identity, installation_id)?;
        let mut aliases = None;
        let body = match request.body {
            HttpBody::Bytes(bytes) if responses => {
                let bytes = drop_breakpoints(cache::shape(bytes, None));
                let bytes = if shape {
                    let headers = builder
                        .headers_ref()
                        .ok_or_else(|| invalid_config("invalid request URI or headers"))?;
                    let (bytes, mut mapping) = shape::request(&bytes, headers)?;
                    if excludes_tools(headers) {
                        mapping.echo_tools = Some(sent_tools(&bytes));
                    }
                    aliases = Some(mapping);
                    bytes
                } else {
                    shape::priority_tier_body(bytes)
                };
                if let Some(headers) = builder.headers_mut() {
                    routing_hint(headers, identity.is_some(), operation, &bytes);
                }
                HttpBody::Bytes(account_identity.body(bytes)?)
            }
            HttpBody::Bytes(bytes)
                if matches!(operation, Operation::CreateImage | Operation::EditImage) =>
            {
                let bytes = if operation == Operation::CreateImage {
                    shape::images::create(&bytes)?
                } else {
                    shape::images::edit(&request.headers, &bytes)?
                };
                if let Some(headers) = builder.headers_mut() {
                    headers.insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json"),
                    );
                    headers.remove(header::CONTENT_LENGTH);
                }
                HttpBody::Bytes(bytes)
            }
            other => other,
        };
        let request = builder
            .body(body)
            .map_err(|error| invalid_config(error.to_string()))?;
        Ok((request, aliases))
    }

    fn build<B>(
        &self,
        ctx: PrepareContext<'_, B>,
        websocket: bool,
        identity: Option<&Identity>,
        installation_id: Option<&str>,
    ) -> Result<(http::request::Builder, WireRequest<B>), UpstreamError> {
        let config = CodexConfig::from_view(ctx.provider)?;
        let account = account(&ctx.credential)?;
        let mut request = ctx.request;
        let url = match ctx.endpoint_override {
            Some(url) => url.to_owned(),
            None if ctx.operation.operation == Operation::CreateRealtimeClientSecret => {
                "https://api.openai.com/v1/realtime/client_secrets".to_owned()
            }
            None if ctx.operation.operation == Operation::HangupRealtimeCall => {
                let route = gproxy_protocol::wire::openai::realtime::RealtimeRoute::from_request(
                    &request.method,
                    &request.path,
                );
                let Some(gproxy_protocol::wire::openai::realtime::RealtimeRoute::HangupCall {
                    call_id,
                }) = route
                else {
                    return Err(invalid_request("invalid realtime hangup path"));
                };
                format!("https://api.openai.com/v1/realtime/calls/{call_id}/hangup")
            }
            None => {
                let (base, _) = base_urls(ctx.provider);
                let path = if ctx.operation.operation == Operation::CreateRealtimeCall {
                    realtime::call_path(ctx.provider, &request.path)?
                } else {
                    operation_path(ctx.operation.operation)?
                };
                format!("{base}{path}")
            }
        };
        let url = if websocket {
            url.replacen("https://", "wss://", 1)
                .replacen("http://", "ws://", 1)
        } else {
            url
        };
        let query = request.query.take().filter(|q| !q.is_empty());
        let uri = match query {
            Some(q) => format!("{url}?{q}"),
            None => url,
        };
        let allowlist = HeaderAllowlist::from_view_for(ctx.provider, CLI_HEADERS)?;
        let mut headers = backend_headers(
            &config,
            &account,
            Some((&request.headers, allowlist.as_ref())),
        )?;
        if websocket {
            headers.insert(
                HeaderName::from_static("openai-beta"),
                HeaderValue::from_static(RESPONSES_WS_BETA),
            );
        }
        if let Some(identity) = identity {
            identity::apply(&mut headers, identity);
        }
        if request_kind(ctx.operation.operation).is_some() {
            identity::AccountIdentity::new(&account, installation_id, &config.originator)
                .headers(&mut headers)?;
        }
        let mut builder = http::Request::builder()
            .method(request.method.clone())
            .uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        Ok((builder, request))
    }
}

impl UpstreamKind for Codex {
    fn id(&self) -> &'static str {
        ID
    }

    fn default_connection(&self) -> Option<ConnectionConfig> {
        Some(default_connection())
    }

    fn credential_refresh(&self) -> Option<&dyn CredentialRefresh> {
        Some(self)
    }

    fn oauth_authorization_code(&self) -> Option<&dyn OAuthAuthorizationCode> {
        Some(self)
    }

    fn oauth_device_code(&self) -> Option<&dyn OAuthDeviceCode> {
        Some(self)
    }
}

impl BaseChannel for Codex {
    /// A ChatGPT account: both OAuth flows, a refreshable token, account
    /// limits at `/wham/usage`, the CLI's own backend endpoints, and Responses
    /// over a WebSocket as well as HTTP.
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "OpenAI Codex (ChatGPT)",
            credential_kinds: vec!["oauth"],
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::AuthorizationCode, LoginMode::DeviceCode],
            capabilities: ChannelCapabilities {
                refresh: true,
                quota_query: true,
                quota_reset: true,
                services: true,
                websocket: true,
                paid_usage: true,
            },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Codex backend origin and prefix; defaults to https://chatgpt.com/backend-api/codex. Provider column, not config JSON.",
                ).with_placeholder(super::config::DEFAULT_BASE_URL),
                ConfigKey::optional(
                    "issuer",
                    ConfigKeyKind::String,
                    "OAuth issuer used for login and refresh; defaults to https://auth.openai.com.",
                ).with_placeholder(super::config::DEFAULT_ISSUER),
                ConfigKey::optional(
                    "originator",
                    ConfigKeyKind::String,
                    "The `originator` the backend sees; defaults to codex_cli_rs.",
                ).with_placeholder(super::config::DEFAULT_ORIGINATOR),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static headers added to every backend request.",
                ),
                ConfigKey::optional(
                    "synthesize_cli_identity",
                    ConfigKeyKind::Bool,
                    "Give non-CLI clients the CLI's session, thread, window and turn identity headers. On by default.",
                ),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    fn default_conversion_target(
        &self,
        _provider: ProviderView<'_>,
        source: OperationKey,
    ) -> Option<OperationKey> {
        matches!(
            source.operation,
            Operation::GenerateContent | Operation::StreamGenerateContent
        )
        .then_some(OperationKey {
            operation: Operation::StreamGenerateContent,
            dialect: Dialect::OpenAi,
        })
    }

    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent => vec![Dialect::OpenAiResponsesWebSocket],
            Operation::StreamGenerateContent => {
                vec![Dialect::OpenAi, Dialect::OpenAiResponsesWebSocket]
            }
            Operation::ListModels
            | Operation::GetModel
            | Operation::CompactContent
            | Operation::SummarizeMemory
            | Operation::CreateRealtimeClientSecret
            | Operation::HangupRealtimeCall
            | Operation::CreateRealtimeCall
            | Operation::ConnectRealtime
            | Operation::WebSearch
            | Operation::CreateImage
            | Operation::EditImage => vec![Dialect::OpenAi],
            _ => Vec::new(),
        }
    }

    /// Buffered Responses bodies lose the magic cache strings and their
    /// cache breakpoints.
    /// Plain preparation replaces device identity without reading state;
    /// the asynchronous Responses operations also buffer streamed JSON. The
    /// Responses operations below read and write channel state around it.
    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        if matches!(
            ctx.operation.operation,
            Operation::ListModels | Operation::GetModel
        ) {
            return models::prepare(ctx);
        }
        self.prepare_with(ctx, None, None)
            .map(|(request, _)| request)
    }

    fn prepare_connect(
        &self,
        ctx: PrepareContext<'_, ()>,
    ) -> Result<http::Request<()>, UpstreamError> {
        if ctx.operation.operation == Operation::ConnectRealtime {
            return realtime::prepare_connect(ctx);
        }
        let (builder, _) = self.build(ctx, true, None, None)?;
        builder
            .body(())
            .map_err(|error| invalid_config(error.to_string()))
    }

    fn list_models<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(models::invoke(Operation::ListModels, context))
    }
    fn get_model<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(models::invoke(Operation::GetModel, context))
    }

    fn generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(self.responses_http(Operation::GenerateContent, context))
    }

    fn stream_generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(self.responses_http(Operation::StreamGenerateContent, context))
    }

    fn compact_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(self.responses_http(Operation::CompactContent, context))
    }

    fn generate_content_websocket<'a>(
        &'a self,
        context: OperationContext<'a, ()>,
    ) -> UpstreamFuture<'a, UpstreamConnection> {
        Box::pin(self.responses_websocket(Operation::GenerateContent, context))
    }

    fn stream_generate_content_websocket<'a>(
        &'a self,
        context: OperationContext<'a, ()>,
    ) -> UpstreamFuture<'a, UpstreamConnection> {
        Box::pin(self.responses_websocket(Operation::StreamGenerateContent, context))
    }

    fn create_realtime_call<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(realtime::create_call(self, context))
    }

    fn quota_query(&self) -> Option<&dyn QuotaQuery> {
        Some(self)
    }
    fn quota_reset(&self) -> Option<&dyn QuotaReset> {
        Some(self)
    }
    fn quota_model(&self) -> Option<&dyn QuotaModel> {
        Some(self)
    }
    fn quota_headers(&self) -> Option<&dyn QuotaHeaders> {
        Some(self)
    }
    fn services(&self) -> Option<&dyn ChannelServices> {
        Some(self)
    }
}

/// The backend refuses `prompt_cache_breakpoint` on every model it serves
/// ("not supported on this model", 2026-11-30); it caches by prefix itself.
fn drop_breakpoints(bytes: Bytes) -> Bytes {
    const FIELD: &str = "prompt_cache_breakpoint";
    if !bytes.windows(FIELD.len()).any(|window| window == FIELD.as_bytes()) {
        return bytes;
    }
    let Ok(mut body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return bytes;
    };
    fn strip(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                object.remove(FIELD);
                object.values_mut().for_each(strip);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut body);
    Bytes::from(body.to_string())
}
