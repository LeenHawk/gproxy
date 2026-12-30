//! GitHub Copilot CLI: a GitHub account's Copilot seat, reached the way the
//! `copilot` CLI reaches it.
//!
//! Requests follow an offline capture of Copilot CLI 1.0.129 on Linux. File
//! names in the comments refer to 1.0.77 (`@github/copilot-linux-x64`:
//! `app.js` and the strings of its `runtime.node`). The credential a person
//! acquires is a GitHub OAuth token from GitHub's device flow with the CLI's
//! own OAuth app, and that token is what every call presents as its bearer:
//! the account probe on api.github.com and Chat Completions on the Copilot
//! origin alike. The CLI mints no short-lived Copilot token.
//!
//! The secret is therefore `{access_token: <github>}`. The login asks
//! `copilot_internal/user` who signed in and where the seat is served
//! (`endpoints.api`), and records those as public facts; the refresh is the
//! same probe, which also learns when GitHub stops honouring the token
//! (`oauth.rs`). A credential from the channel's earlier design — the VS Code
//! Copilot Chat app's GitHub token beside a minted Copilot token, under v4's
//! or v3's names — is refused with a request to sign in again.
//!
//! Calls to the Copilot backend carry the CLI's identity and ids for the
//! machine, session and turn, plus `x-initiator`, which says whether a person
//! or the agent itself is asking (`identity.rs`). The origin is the one the
//! probe reported, unless the operator names one.
//!
//! Generation goes to `/chat/completions` or `/responses`, whichever the
//! model is served on (`endpoints.rs`); Copilot's Responses stream is relayed
//! with each item kept under one id (`item_ids.rs`).
//!
//! **v3 infrastructure that has no v4 counterpart.** v3's `routes.rs`
//! (`SurfaceTable` written with the `route!` macro) is replaced by
//! `native_dialects` plus the host's protocol conversion. v3's `ChannelLogin`
//! becomes `OAuthDeviceCode`. v3's `StreamDecoder` is gone: the backend
//! answers Chat Completions SSE verbatim, and the host reads usage from it as
//! it is. v3's `model.rs` rewrote the body only to substitute the upstream
//! model name, which v4's host has already done before `prepare` is reached.
//! v3's `ChannelTrafficPolicy` (no client request header forwarded at all)
//! has no v4 counterpart; an operator who wants it writes
//! `allowed_headers: []`, and the CLI's own headers survive it because they
//! are declared as `CLI_HEADERS`.

mod auth;
mod config;
mod endpoints;
mod identity;
mod item_ids;
mod oauth;
mod quota;
mod request;

pub use config::{
    AccountType, BUSINESS_BASE_URL, CopilotCliConfig, DEFAULT_CLIENT_ID,
    DEFAULT_DEVICE_AUTHORIZATION_URL, DEFAULT_GITHUB_API_URL, DEFAULT_TOKEN_URL,
    ENTERPRISE_BASE_URL, ID, INDIVIDUAL_BASE_URL,
};
pub use identity::CLI_HEADERS;
pub use quota::QUOTA_SOURCE;

use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, HOST_CONFIG_KEYS, OperationContext,
    PrepareContext, QuotaQuery,
};
use gproxy_client::ConnectionConfig;
use gproxy_protocol::connection::Bytes;
use gproxy_protocol::{Dialect, HttpBody, Operation, OperationKey, WireResponse};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, CredentialRefresh, LoginMode, OAuthDeviceCode, ProviderView,
    UpstreamError, UpstreamFuture, UpstreamKind,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct CopilotCli;

impl UpstreamKind for CopilotCli {
    fn id(&self) -> &'static str {
        ID
    }

    fn default_connection(&self) -> Option<ConnectionConfig> {
        Some(ConnectionConfig {
            gzip: true,
            brotli: true,
            deflate: true,
            zstd: true,
            ..gproxy_client::cli::copilot()
        })
    }

    /// A credential from the channel's earlier design cannot be used: its
    /// GitHub token belongs to another OAuth app.
    fn validate_credential_secret(&self, secret: &serde_json::Value) -> Result<(), UpstreamError> {
        if auth::legacy(secret) {
            return Err(UpstreamError::InvalidConfig(auth::LEGACY_REASON.into()));
        }
        Ok(())
    }

    fn oauth_device_code(&self) -> Option<&dyn OAuthDeviceCode> {
        Some(self)
    }

    fn credential_refresh(&self) -> Option<&dyn CredentialRefresh> {
        Some(self)
    }
}

impl BaseChannel for CopilotCli {
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "GitHub Copilot CLI",
            credential_kinds: vec!["oauth"],
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::DeviceCode],
            capabilities: ChannelCapabilities {
                refresh: true,
                quota_query: true,
                paid_usage: true,
                ..Default::default()
            },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Copilot inference origin; defaults to the one GitHub reports for the account. Provider column, not config JSON.",
                ),
                ConfigKey::optional(
                    "account_type",
                    ConfigKeyKind::String,
                    "`individual`, `business` or `enterprise`. Overrides the inference origin GitHub reports when base_url names none.",
                ),
                ConfigKey::optional(
                    "github_api_url",
                    ConfigKeyKind::String,
                    "Where the account is probed (copilot_internal/user); defaults to https://api.github.com.",
                ).with_placeholder(config::DEFAULT_GITHUB_API_URL),
                ConfigKey::optional(
                    "device_authorization_url",
                    ConfigKeyKind::String,
                    "Where the device login starts; defaults to GitHub's device code endpoint.",
                ).with_placeholder(config::DEFAULT_DEVICE_AUTHORIZATION_URL),
                ConfigKey::optional(
                    "token_url",
                    ConfigKeyKind::String,
                    "Where the device login polls for the GitHub token.",
                ).with_placeholder(config::DEFAULT_TOKEN_URL),
                ConfigKey::optional(
                    "scope",
                    ConfigKeyKind::String,
                    "Scope the device login asks for; defaults to the CLI's own.",
                ),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static headers added to every inference request.",
                ),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    /// The Copilot backend serves Chat Completions, Responses and a
    /// catalogue; every other dialect is the host's conversion problem.
    fn native_dialects(&self, provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        self.native_dialects_for_model(provider, operation, None)
    }

    /// Generation is served on the wires the model's catalogue entry names.
    fn native_dialects_for_model(
        &self,
        _: ProviderView<'_>,
        operation: Operation,
        model: Option<&str>,
    ) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => {
                endpoints::dialects(model)
            }
            // The OpenAI model list is `ListModels / OpenAi`; the protocol has
            // no Chat Completions variant of it.
            Operation::ListModels => vec![Dialect::OpenAi],
            _ => Vec::new(),
        }
    }

    /// A Claude or Gemini client of a model served on both wires goes to
    /// Responses (`endpoints::preferred`).
    fn default_conversion_target_for_model(
        &self,
        _: ProviderView<'_>,
        source: OperationKey,
        model: Option<&str>,
    ) -> Option<OperationKey> {
        (matches!(source.dialect, Dialect::Claude | Dialect::Gemini)
            && matches!(
                source.operation,
                Operation::GenerateContent | Operation::StreamGenerateContent
            ))
        .then(|| OperationKey {
            operation: source.operation,
            dialect: endpoints::preferred(model),
        })
    }

    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        request::build(ctx)
    }

    /// The catalogue as Copilot sent it; the wires of every model it lists
    /// are remembered on the way.
    fn list_models<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(async move {
            let mut response = send(self, Operation::ListModels, context).await?;
            if response.status.is_success() {
                let body = crate::channel::read_body(std::mem::replace(
                    &mut response.body,
                    HttpBody::Bytes(Bytes::new()),
                ))
                .await?;
                endpoints::record(&body);
                response.body = HttpBody::Bytes(body);
            }
            Ok(response)
        })
    }

    fn stream_generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(async move {
            let responses = context.dialect == Dialect::OpenAi;
            let mut response = send(self, Operation::StreamGenerateContent, context).await?;
            if responses && response.status.is_success() {
                let body = std::mem::replace(&mut response.body, HttpBody::Bytes(Bytes::new()));
                response.body = item_ids::stabilize(body);
            }
            Ok(response)
        })
    }

    fn quota_query(&self) -> Option<&dyn QuotaQuery> {
        Some(self)
    }
    fn quota_model(&self) -> Option<&dyn crate::channel::QuotaModel> {
        Some(self)
    }
}

/// One call the way the default operations make it.
async fn send(
    channel: &CopilotCli,
    operation: Operation,
    context: OperationContext<'_>,
) -> Result<WireResponse<HttpBody>, UpstreamError> {
    let request = channel.prepare(PrepareContext {
        provider: context.provider,
        credential: context.credential,
        operation: OperationKey {
            operation,
            dialect: context.dialect,
        },
        request: context.request,
        endpoint_override: context.endpoint_override,
    })?;
    Ok(context.client.send(request).await?)
}
