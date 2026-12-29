//! Bind the standalone vendor implementations to v5 operations and clients.
//! No v4 router, persistence layer or accounting runs here.
mod account;
mod endpoints;
mod fields;
mod issuer;
pub use account::{Callback, Challenge, Login, LoginRequest, Progress};
pub use endpoints::Endpoints;
pub use fields::{
    ChannelInfo, CredentialField, CredentialFile, CredentialForm, channel_info, options,
};
pub use issuer::Issuer;
mod operations;
mod quota;
mod rejection;
pub use quota::{
    End, Level, Limit, Models, Outcome, Quota, QuotaReport, Redeem, Redeemed, ReportAllowance,
    ReportEntry, ReportModels, ReportReset, ReportRow, ReportSubject, ReportValue, ResetError,
    ResetOption, Resets,
};
mod service;
pub use service::{Binding, Caller, CallerTotals, HostError, Reach, service};
mod state;
mod transport;
mod usage;

use crate::{Failure, Target};
use futures_util::future::BoxFuture;
use gproxy_cache::Cache;
use gproxy_client::{Connection, OutboundClient};
use gproxy_protocol::{
    OperationKind,
    transport::{Body, Handshake, Request, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};
pub use v4_channel::ChannelDescriptor;
use v4_channel::{BaseChannel, ChannelBinding, channels};
use v4_protocol::capability::CapabilityError;
pub use v4_upstream::{ConfigKeyKind, RefreshReason};
use v4_upstream::{
    CredentialCompletion, CredentialContext, CredentialRefresh, CredentialUpdate, CredentialView,
    ProviderView, UpstreamError,
};

static CHANNELS: LazyLock<BTreeMap<&'static str, Arc<dyn BaseChannel>>> = LazyLock::new(|| {
    channels::compiled_in()
        .into_iter()
        .map(|c| (c.id(), c))
        .collect()
});

pub fn catalog() -> impl Iterator<Item = ChannelDescriptor> {
    CHANNELS.values().map(|c| {
        let mut descriptor = c.descriptor();
        // The gateway applies these itself. They are fields of its provider, or
        // have no effect.
        if c.id() == "custom" {
            // The custom implementation supports a socket when the configured
            // dialects include openai_responses_websocket.
            descriptor.capabilities.websocket = true;
        }
        descriptor.config_keys.retain(|key| {
            !matches!(key.name, "credential_strategy" | "forward_thinking")
                && !(matches!(c.id(), "aws_bedrock" | "azure" | "vertex" | "vercel")
                    && key.name.starts_with("fallback_"))
        });
        if matches!(
            c.id(),
            "custom" | "opendesign" | "opencodego" | "opencodezen"
        ) {
            descriptor
                .config_keys
                .push(v4_upstream::ConfigKey::optional(
                    "function_tools_only",
                    ConfigKeyKind::Bool,
                    "Wrap custom text tools for Chat endpoints that only accept functions.",
                ));
        }
        descriptor
    })
}

pub fn available(id: &str) -> bool {
    CHANNELS.contains_key(id)
}

/// Whether the channel can renew any of its credentials.
pub fn renewable(channel: &str) -> bool {
    CHANNELS
        .get(channel)
        .is_some_and(|kind| kind.credential_refresh().is_some())
}

/// A channel can accept static keys beside logins that it renews.
fn refresher<'a>(
    channel: &'a dyn BaseChannel,
    view: &CredentialView<'_>,
) -> Option<&'a dyn CredentialRefresh> {
    channel
        .credential_refresh()
        .filter(|refresh| refresh.supports(view))
}

/// Both transport contracts serialize the same connection settings, except that
/// v5 has a single backend.
fn connection(
    config: Option<v4_client::ConnectionConfig>,
) -> Result<gproxy_client::ConnectionConfig, &'static str> {
    let Some(config) = config else {
        return Ok(Default::default());
    };
    let invalid = |_| "invalid channel connection defaults";
    let mut value = serde_json::to_value(config).map_err(invalid)?;
    if let Some(fields) = value.as_object_mut() {
        fields.remove("backend");
    }
    let mut config: gproxy_client::ConnectionConfig =
        serde_json::from_value(value).map_err(invalid)?;
    config.redirect_max_hops = 0;
    Ok(config)
}

/// The client a channel presents without a credential, as while signing in.
pub fn connection_config(channel: &str) -> Result<gproxy_client::ConnectionConfig, &'static str> {
    connection(
        CHANNELS
            .get(channel)
            .and_then(|vendor| vendor.default_connection()),
    )
}

/// Some channels accept credentials of different clients.
pub fn credential_connection(
    channel: &str,
    provider_id: &str,
    base_url: Option<&str>,
    config: &Value,
    account: &Account,
) -> Result<gproxy_client::ConnectionConfig, &'static str> {
    connection(CHANNELS.get(channel).and_then(|vendor| {
        vendor.credential_connection(
            ProviderView {
                id: provider_id,
                channel: vendor.id(),
                base_url,
                config,
            },
            account.view(provider_id),
        )
    }))
}

#[derive(Deserialize, Serialize)]
pub struct Material {
    pub auth_kind: String,
    pub secret: Value,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
}

impl Material {
    /// Import the complete credential, including fields unknown to the gateway.
    /// `current` completes one that the gateway issues itself.
    pub fn import(
        channel: &str,
        text: &str,
        public_base_url: Option<&str>,
        current: Option<&Self>,
    ) -> Result<Self, &'static str> {
        if text.trim().is_empty() {
            return Err("empty channel credential");
        }
        let invalid = "invalid channel credential";
        let raw: Value = if text.trim_start().starts_with('{') {
            serde_json::from_str(text).map_err(|_| invalid)?
        } else {
            json!({"api_key":text})
        };
        Self::import_value(channel, raw, public_base_url, current)
    }

    fn import_value(
        channel: &str,
        raw: Value,
        public_base_url: Option<&str>,
        current: Option<&Self>,
    ) -> Result<Self, &'static str> {
        let kind = CHANNELS.get(channel).ok_or("unknown channel")?;
        let invalid = "invalid channel credential";
        let mut material = if raw.get("auth_kind").is_some() && raw.get("secret").is_some() {
            serde_json::from_value(raw).map_err(|_| invalid)?
        } else {
            let auth_kind = if channel == "aws_bedrock" && raw.get("access_key_id").is_some() {
                "aws_access_key"
            } else if channel == "vertex" {
                "service_account"
            } else if raw.get("api_key").is_some() {
                "api_key"
            } else if raw.get("access_token").is_some() || raw.get("refresh_token").is_some() {
                "oauth"
            } else {
                kind.descriptor()
                    .credential_kinds
                    .first()
                    .copied()
                    .ok_or(invalid)?
            };
            Self {
                auth_kind: auth_kind.into(),
                expires_at_ms: raw.get("expires_at_ms").and_then(Value::as_i64),
                secret: raw,
                metadata: json!({}),
            }
        };
        if !kind
            .descriptor()
            .credential_kinds
            .contains(&material.auth_kind.as_str())
        {
            return Err("unsupported credential kind for this channel");
        }
        if let Some(completed) = kind
            .complete_credential(
                &material.auth_kind,
                &material.secret,
                current
                    .filter(|current| current.auth_kind == material.auth_kind)
                    .map(|current| &current.secret),
                CredentialCompletion { public_base_url },
            )
            .map_err(|_| invalid)?
        {
            material.secret = completed.secret;
            if let Some(Value::Object(extra)) = completed.metadata {
                if material.metadata.is_null() {
                    material.metadata = json!({});
                }
                material
                    .metadata
                    .as_object_mut()
                    .ok_or(invalid)?
                    .extend(extra);
            }
        }
        kind.validate_credential_secret(&material.secret)
            .map_err(|_| invalid)?;
        // Paid usage is granted by the host's credential policy only.
        if let Some(metadata) = material.metadata.as_object_mut() {
            metadata.remove("allow_paid_usage");
        }
        if material.expires_at_ms.is_none() {
            material.expires_at_ms = kind.initial_credential_expiry(&material.secret);
        }
        Ok(material)
    }
}

pub struct Account {
    pub id: String,
    pub version: i64,
    pub material: Material,
}

impl Account {
    fn view<'a>(&'a self, provider_id: &'a str) -> CredentialView<'a> {
        CredentialView {
            id: &self.id,
            provider_id,
            auth_kind: &self.material.auth_kind,
            secret: &self.material.secret,
            metadata: &self.material.metadata,
            version: self.version,
            expires_at_ms: self.material.expires_at_ms,
        }
    }
    /// Whether the channel renews this account on a timer while it is idle.
    pub fn keepalive(&self, channel: &str, provider_id: &str) -> bool {
        let view = self.view(provider_id);
        CHANNELS
            .get(channel)
            .and_then(|kind| refresher(kind.as_ref(), &view))
            .is_some_and(|refresh| refresh.keepalive(&view))
    }
    pub fn due(&self, channel: &str, provider_id: &str, now_ms: i64) -> bool {
        let view = self.view(provider_id);
        CHANNELS
            .get(channel)
            .and_then(|kind| refresher(kind.as_ref(), &view))
            .is_some_and(|refresh| refresh.proactive_refresh_reason(view, now_ms).is_some())
    }
    fn updated(&self, update: CredentialUpdate) -> Material {
        Material {
            auth_kind: self.material.auth_kind.clone(),
            secret: update.secret,
            metadata: update
                .metadata
                .unwrap_or_else(|| self.material.metadata.clone()),
            expires_at_ms: update.expires_at_ms,
        }
    }
}

pub trait Save: Send + Sync {
    fn replace<'a>(
        &'a self,
        account: &'a Account,
        next: &'a Material,
    ) -> BoxFuture<'a, Result<i64, Failure>>;

    /// Store a credential that arrived with a response. If another writer
    /// replaced this version first, that credential stays and this is no error.
    fn rotate<'a>(
        &'a self,
        account: &'a Account,
        next: &'a Material,
    ) -> BoxFuture<'a, Result<(), Failure>>;
}

pub enum RenewError {
    /// The vendor ended this login for good.
    Rejected(String),
    Failed,
}

pub struct Provider {
    channel: Arc<dyn BaseChannel>,
    id: String,
    base_url: Option<String>,
    config: Value,
    endpoints: Arc<Endpoints>,
    client: Arc<transport::Client>,
    cache: Arc<dyn Cache>,
    save: Arc<dyn Save>,
}

pub struct Host {
    pub http: Arc<dyn OutboundClient>,
    pub socket: Option<Arc<dyn OutboundClient>>,
    pub endpoints: Arc<Endpoints>,
    pub cache: Arc<dyn Cache>,
    pub save: Arc<dyn Save>,
}

impl Provider {
    pub fn new(
        id: String,
        channel: &str,
        base_url: Option<String>,
        config: Value,
        host: Host,
    ) -> Result<Self, &'static str> {
        let channel = CHANNELS.get(channel).ok_or("unknown channel")?.clone();
        let client = Arc::new(transport::Client {
            http: host.http,
            socket: host.socket,
            rotation: None,
        });
        Ok(Self {
            channel,
            id,
            base_url,
            config,
            endpoints: host.endpoints,
            client,
            cache: host.cache,
            save: host.save,
        })
    }

    fn view(&self) -> ProviderView<'_> {
        ProviderView {
            id: &self.id,
            channel: self.channel.id(),
            base_url: self.base_url.as_deref(),
            config: &self.config,
        }
    }

    fn context<'a>(
        &'a self,
        account: &'a Account,
        client: &'a transport::Client,
    ) -> CredentialContext<'a> {
        CredentialContext {
            provider: self.view(),
            credential: account.view(&self.id),
            client,
        }
    }

    /// A custom upstream has sockets only if its dialects declare them.
    pub fn websocket(&self) -> bool {
        self.client.socket.is_some()
            && match self.channel.id() {
                "custom" => self.config["dialects"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|d| d == "openai_responses_websocket")),
                _ => self.channel.descriptor().capabilities.websocket,
            }
    }

    pub fn function_tools_only(&self) -> bool {
        self.channel.id() == "nvidia"
            || self
                .config
                .get("function_tools_only")
                .and_then(Value::as_bool)
                == Some(true)
    }

    pub fn due(&self, account: &Account, now_ms: i64) -> Option<RefreshReason> {
        let view = account.view(&self.id);
        refresher(self.channel.as_ref(), &view)?.proactive_refresh_reason(view, now_ms)
    }

    pub async fn renew(
        &self,
        account: &Account,
        reason: RefreshReason,
    ) -> Result<Account, RenewError> {
        let refresh = self
            .channel
            .credential_refresh()
            .ok_or(RenewError::Failed)?;
        let update = refresh
            .refresh_with_reason(self.context(account, &self.client), reason)
            .await
            .map_err(|error| match error {
                // The vendor implementation knows which verdicts can be lifted.
                UpstreamError::RefreshRejected(why) if refresh.persist_rejection(&why) => {
                    RenewError::Rejected(why)
                }
                _ => RenewError::Failed,
            })?;
        let next = account.updated(update);
        let version = self
            .save
            .replace(account, &next)
            .await
            .map_err(|_| RenewError::Failed)?;
        Ok(Account {
            id: account.id.clone(),
            version,
            material: next,
        })
    }

    async fn rotate(
        &self,
        account: &Account,
        request: &http::Request<()>,
        headers: &mut http::HeaderMap,
    ) -> Result<(), CapabilityError> {
        if let Some(refresh) = self.channel.credential_refresh()
            && let Some(update) = refresh.response_update(account.view(&self.id), request, headers)
        {
            self.save
                .rotate(account, &account.updated(update))
                .await
                .map_err(|_| state::storage())?;
        }
        Ok(())
    }

    /// The client for calls with a stored account. Renewal does not use it: it
    /// saves its own result.
    fn client(self: &Arc<Self>, account: &Arc<Account>) -> Arc<transport::Client> {
        // A response can only replace a credential that the channel renews.
        if refresher(self.channel.as_ref(), &account.view(&self.id)).is_none() {
            return self.client.clone();
        }
        Arc::new(transport::Client {
            http: self.client.http.clone(),
            socket: self.client.socket.clone(),
            rotation: Some((self.clone(), account.clone())),
        })
    }

    fn bind<'a>(self: &'a Arc<Self>, account: &'a Arc<Account>) -> ChannelBinding<'a> {
        let state = state::State {
            cache: self.cache.clone(),
            prefix: format!(
                "vendor:{}:{}:{}:{}:{}:",
                self.channel.id(),
                self.id.len(),
                self.id,
                account.id.len(),
                account.id
            ),
        };
        ChannelBinding::new(
            self.channel.as_ref(),
            self.view(),
            account.view(&self.id),
            self.client(account),
        )
        .state(Arc::new(state))
    }

    pub async fn send(
        self: &Arc<Self>,
        account: Arc<Account>,
        target: &Target,
        request: Request,
    ) -> Result<Response, Failure> {
        let stream = matches!(
            target.operation.kind(),
            OperationKind::GenerateContent | OperationKind::CreateInteraction
        ) && streaming(&request);
        let key = operations::key(target.operation, stream).ok_or_else(unsupported)?;
        let endpoint = self.endpoints.resolve(target, || stream, &request.path)?;
        let Request {
            method,
            path,
            query,
            headers,
            body,
        } = request;
        let wire = v4_protocol::WireRequest {
            method,
            path,
            query,
            headers,
            body: transport::body(body),
        };
        let response = self
            .bind(&account)
            .endpoint(endpoint.as_ref().map(|e| e.url()))
            .send(key, wire)
            .await;
        match response {
            Ok(response) => Ok(transport::response(response)),
            // Its error event can follow output that was already charged.
            Err(UpstreamError::UpstreamResponse { .. }) if self.channel.id() == "commandcode" => {
                Err(Failure::InvalidResponse("generation failed".into()))
            }
            // A preliminary call was refused. It says as much as a direct answer.
            Err(UpstreamError::UpstreamResponse { status, body }) if status.is_client_error() => {
                let mut headers = http::HeaderMap::new();
                if matches!(body.first(), Some(b'{' | b'[')) {
                    headers.insert(
                        http::header::CONTENT_TYPE,
                        http::HeaderValue::from_static("application/json"),
                    );
                }
                Ok(Response {
                    status,
                    headers,
                    body: Body::Complete(body),
                })
            }
            Err(error) => Err(failed(error)),
        }
    }

    pub async fn connect(
        self: &Arc<Self>,
        account: Arc<Account>,
        target: &Target,
        request: Handshake,
    ) -> Result<Connection, Failure> {
        let key = operations::key(target.operation, true).ok_or_else(unsupported)?;
        let mut endpoint = self.endpoints.resolve(target, || false, &request.path)?;
        // Codex adds the ID of an existing session itself.
        if let Some(endpoint) = &mut endpoint
            && self.channel.id() != "codex"
        {
            endpoint.join(&request.path);
        }
        let socket = self
            .bind(&account)
            .endpoint(endpoint.as_ref().map(|e| e.url()))
            .connect(key, transport::request(request))
            .await
            .map_err(failed)?;
        Ok(transport::connection(socket))
    }
}

pub fn streaming(request: &Request) -> bool {
    if request.path.ends_with(":streamGenerateContent") {
        return true;
    }
    #[derive(Deserialize)]
    struct Flags {
        stream: Option<bool>,
    }
    if let Body::Complete(bytes) = &request.body
        && let Ok(Flags {
            stream: Some(stream),
        }) = serde_json::from_slice(bytes)
    {
        return stream;
    }
    request
        .query
        .as_deref()
        .is_some_and(|q| q.split('&').any(|v| v == "stream=true"))
        || request
            .headers
            .get(http::header::ACCEPT)
            .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"))
}

fn unsupported() -> Failure {
    Failure::InvalidResponse("unsupported channel operation".into())
}
fn failed(error: UpstreamError) -> Failure {
    match error {
        UpstreamError::UpstreamResponse { status, .. } => Failure::Rejected(status),
        UpstreamError::UnsupportedOperation(_) | UpstreamError::WrongTransport(_) => unsupported(),
        UpstreamError::InvalidRequest(_) => Failure::Rejected(http::StatusCode::BAD_REQUEST),
        _ => Failure::Transport("channel exchange failed".into()),
    }
}
