//! Bind the standalone vendor implementations to v5 operations and clients.
//! No v4 router, persistence layer or accounting runs here.
mod account;
mod fields;
pub use account::{Callback, Challenge, Login, LoginRequest, Progress};
pub use fields::{
    ChannelInfo, CredentialField, CredentialFile, CredentialForm, channel_info, options,
};
mod operations;
mod quota;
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
use gpmux_cache::Cache;
use gpmux_client::{Connection, OutboundClient};
use gpmux_protocol::{
    OperationKind,
    transport::{Body, Handshake, Request, Response},
};
pub use gproxy_channel::ChannelDescriptor;
use gproxy_channel::{BaseChannel, ChannelBinding, channels};
use gproxy_protocol::capability::CapabilityError;
pub use gproxy_upstream::ConfigKeyKind;
use gproxy_upstream::{
    CredentialCompletion, CredentialContext, CredentialUpdate, CredentialView, ProviderView,
    RefreshReason, UpstreamError,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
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
        // These options were consumed by v4's host. Do not publish inert
        // settings as editable vendor features.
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
                .push(gproxy_upstream::ConfigKey::optional(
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

/// Both transport contracts serialize the same connection settings. Resolve
/// channel defaults once when constructing a host profile.
pub fn connection_config(channel: &str) -> Result<gpmux_client::ConnectionConfig, &'static str> {
    let Some(config) = CHANNELS
        .get(channel)
        .and_then(|vendor| vendor.default_connection())
    else {
        return Ok(Default::default());
    };
    let mut config: gpmux_client::ConnectionConfig = serde_json::to_value(config)
        .and_then(serde_json::from_value)
        .map_err(|_| "invalid channel connection defaults")?;
    config.redirect_max_hops = 0;
    Ok(config)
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
    pub fn import(
        channel: &str,
        text: &str,
        public_base_url: Option<&str>,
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
        Self::import_value(channel, raw, public_base_url)
    }

    fn import_value(
        channel: &str,
        raw: Value,
        public_base_url: Option<&str>,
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
                None,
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
}

pub struct Provider {
    channel: Arc<dyn BaseChannel>,
    id: String,
    base_url: Option<String>,
    config: Value,
    client: Arc<transport::Client>,
    cache: Arc<dyn Cache>,
    save: Arc<dyn Save>,
}

pub struct Host {
    pub http: Arc<dyn OutboundClient>,
    pub socket: Option<Arc<dyn OutboundClient>>,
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

    fn context<'a>(&'a self, account: &'a Account) -> CredentialContext<'a> {
        CredentialContext {
            provider: self.view(),
            credential: account.view(&self.id),
            client: self.client.as_ref(),
        }
    }

    pub fn websocket(&self) -> bool {
        self.client.socket.is_some()
            && (self.channel.id() == "custom" || self.channel.descriptor().capabilities.websocket)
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
        let refresh = self.channel.credential_refresh()?;
        let view = account.view(&self.id);
        if !refresh.supports(&view) {
            return None;
        }
        refresh.proactive_refresh_reason(view, now_ms)
    }

    pub async fn renew(&self, account: &Account, now_ms: i64) -> Result<Option<Account>, Failure> {
        let Some(reason) = self.due(account, now_ms) else {
            return Ok(None);
        };
        let context = self.context(account);
        let update = self
            .channel
            .credential_refresh()
            .expect("renewable credential")
            .refresh_with_reason(context, reason)
            .await
            .map_err(failed)?;
        let next = account.updated(update);
        let version = self.save.replace(account, &next).await?;
        Ok(Some(Account {
            id: account.id.clone(),
            version,
            material: next,
        }))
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
                .replace(account, &account.updated(update))
                .await
                .map_err(|_| state::storage())?;
        }
        Ok(())
    }

    fn bind<'a>(self: &'a Arc<Self>, account: &'a Arc<Account>) -> ChannelBinding<'a> {
        let client = match self.channel.id() {
            "playground" | "orcaterm" => Arc::new(transport::Client {
                http: self.client.http.clone(),
                socket: self.client.socket.clone(),
                rotation: Some((self.clone(), account.clone())),
            }),
            _ => self.client.clone(),
        };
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
            client,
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
        let Request {
            method,
            path,
            query,
            headers,
            body,
        } = request;
        let wire = gproxy_protocol::WireRequest {
            method,
            path,
            query,
            headers,
            body: transport::body(body),
        };
        let response = self.bind(&account).send(key, wire).await.map_err(failed)?;
        Ok(transport::response(response))
    }

    pub async fn connect(
        self: &Arc<Self>,
        account: Arc<Account>,
        target: &Target,
        request: Handshake,
    ) -> Result<Connection, Failure> {
        let key = operations::key(target.operation, true).ok_or_else(unsupported)?;
        let socket = self
            .bind(&account)
            .connect(key, transport::request(request))
            .await
            .map_err(failed)?;
        Ok(transport::connection(socket))
    }
}

fn streaming(request: &Request) -> bool {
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
