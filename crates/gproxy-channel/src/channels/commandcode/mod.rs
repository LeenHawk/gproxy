//! Command Code CLI 1.88.2. Wire evidence: the npm release's `createModelClient`,
//! `toWireMessages`, `consumeStream`, `buildCommandAuthHeaders` and
//! `fetchUsageData`, recovered in samples/command-code-1.88.2/cli.readable.mjs.
//! See design/commandcode-1.88.2.md for the audit and reproduction commands.
//!
//! The CLI uses /alpha/generate with AI SDK messages and NDJSON events. This
//! channel presents Claude Messages to the host; other dialects use the host's
//! normal conversion. The separate /provider/v1 compatible API is not used
//! for generation. Browser login produces an API key, not a refreshable OAuth
//! token; acquire it through browser authorization or paste an existing API key.

mod config;
mod oauth;
mod quota;
mod request;
mod response;

pub use config::{CommandCodeConfig, DEFAULT_BASE_URL, ID};
pub use request::{CLI_HEADERS, CLI_VERSION};

use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, HOST_CONFIG_KEYS, OperationContext,
    PrepareContext, QuotaQuery,
};
use gproxy_protocol::{Dialect, HttpBody, Operation, OperationKey, WireResponse};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, LoginMode, OAuthAuthorizationCode, ProviderView, UpstreamError,
    UpstreamFuture, UpstreamKind,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct CommandCode;

impl UpstreamKind for CommandCode {
    fn id(&self) -> &'static str {
        ID
    }

    fn default_connection(&self) -> Option<gproxy_client::ConnectionConfig> {
        Some(gproxy_client::cli::command_openclaw())
    }

    fn oauth_authorization_code(&self) -> Option<&dyn OAuthAuthorizationCode> {
        Some(self)
    }
}

impl BaseChannel for CommandCode {
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Command Code",
            credential_kinds: vec!["api_key", "oauth"],
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::ApiKey, LoginMode::AuthorizationCode],
            capabilities: ChannelCapabilities {
                quota_query: true,
                ..Default::default()
            },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Command Code API origin, without /alpha or /provider.",
                )
                .with_placeholder(DEFAULT_BASE_URL),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static upstream headers.",
                ),
                ConfigKey::optional(
                    "project_slug",
                    ConfigKeyKind::String,
                    "Project identity sent to the CLI API; defaults to gproxy.",
                ),
                ConfigKey::optional(
                    "zero_data_retention",
                    ConfigKeyKind::Bool,
                    "Send x-cmd-zdr: 1, matching CMD_ZDR=1 in the CLI.",
                ),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    fn native_dialects(&self, _: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::ListModels => vec![Dialect::OpenAi],
            Operation::GenerateContent | Operation::StreamGenerateContent => vec![Dialect::Claude],
            _ => vec![],
        }
    }

    fn default_conversion_target(
        &self,
        _: ProviderView<'_>,
        source: OperationKey,
    ) -> Option<OperationKey> {
        (matches!(
            source.operation,
            Operation::GenerateContent | Operation::StreamGenerateContent
        ) && source.dialect != Dialect::Claude)
            .then_some(OperationKey {
                operation: source.operation,
                dialect: Dialect::Claude,
            })
    }

    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        request::build(ctx)
    }

    fn generate_content<'a>(
        &'a self,
        ctx: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(response::invoke(self, ctx, false))
    }

    fn stream_generate_content<'a>(
        &'a self,
        ctx: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(response::invoke(self, ctx, true))
    }

    fn list_models<'a>(
        &'a self,
        ctx: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(response::models(self, ctx))
    }

    fn quota_query(&self) -> Option<&dyn QuotaQuery> {
        Some(self)
    }
}
