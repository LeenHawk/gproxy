//! Claude Code: a Claude.ai subscription used through the OAuth surface of
//! `api.anthropic.com`, the way the Claude Code CLI uses it.
//!
//! Wire facts follow Claude Code 2.1.358 (release binary and native captures):
//! PKCE authorization at `claude.com/cai/oauth/authorize`, token exchange and
//! refresh at `platform.claude.com/v1/oauth/token` (JSON bodies), Messages at
//! `{base}/v1/messages?beta=true` with the `oauth-2025-04-20` beta, the
//! CLI's identity headers and its request hygiene (billing system block,
//! `metadata.user_id`, cache-control repair, sampling and prefill fixes),
//! account windows at `{base}/api/oauth/usage` and in the
//! `anthropic-ratelimit-unified-*` response headers. The CLI's other OAuth
//! calls (`/api/oauth/**`, bootstrap, policy limits, organization
//! resources) are `ChannelServices` in `services.rs`.
//!
//! The credential secret is an `OAuthCredential`; account facts a login
//! discovers (`account_uuid`, `device_id`, plan tiers, email) travel in
//! `provider_fields` and, once the host persists them, in the credential's
//! metadata.

mod cch;
mod first_party;
mod hygiene;
mod quota;
mod reset;
mod services;

pub use services::{KIND_FILE, KIND_PLUGIN, KIND_SKILL, service_routes};

use crate::OutboundClient;
use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, ChannelHeaders, ChannelServices,
    HOST_CONFIG_KEYS, HeaderAllowlist, OperationContext, PrepareContext, QuotaHeaders, QuotaModel,
    QuotaQuery, QuotaReset, forwardable,
};
pub use crate::channels::shared::claude_fallback::FallbackMode;
use crate::channels::shared::{cache, claude_fallback, claude_images};
use gproxy_client::{Backend, ConnectionConfig};
use gproxy_protocol::{
    Dialect, HttpBody, Operation, OperationKey, WireRequest, WireResponse, capability::StateWrite,
    connection::Bytes,
};
use gproxy_upstream::{
    AcquiredCredential, AuthorizationCode, AuthorizationRequest, AuthorizationStart, ConfigKey,
    ConfigKeyKind, CredentialRefresh, CredentialUpdate, CredentialView, LoginContext, LoginMode,
    LoginVariant, OAuthAuthorizationCode, OAuthCredential, ProviderView, RefreshContext, RefreshReason,
    UpstreamError, UpstreamFuture, UpstreamKind, UpstreamState,
};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const ID: &str = "claudecode";
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
/// v3 `login.rs` and the CLI's `AUTHORIZE_URL`.
pub const DEFAULT_AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
/// v3 `auth.rs` `TOKEN_URL`; the CLI moved here from api.anthropic.com.
pub const DEFAULT_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
/// The manual-callback redirect the CLI registers (v3 `auth.rs`).
pub const DEFAULT_REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
pub const DEFAULT_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
/// Default refresh scopes verified against CLI 2.1.318, including plugins.
pub const OAUTH_SCOPE: &str = "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
/// Interactive Claude.ai login also offers the organization settings grant.
pub const LOGIN_SCOPE: &str = concat!(
    "org:create_api_key ",
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins user:privacy_consents:write org:desktop_config"
);
pub const OAUTH_BETA: &str = "oauth-2025-04-20";
const AGENT_BETA: &str = "claude-code-20250219";
/// The betas Claude Code 2.1.318 sends on a main-loop Messages call before
/// its feature-specific ones (`samples/claude-code-2.1.318/captures`): the
/// agent marker, then the OAuth beta, then the three every Messages call of
/// the CLI carries, a side call without `thinking` or `context_management`
/// in its body included, and `tool-provenance`, which 2.1.318 sends on every
/// first-party Messages call (after the gated per-turn and mid-conversation
/// betas, which are left out here). A Messages call from a client that sent no beta
/// list of its own (one converted from another dialect) goes out with
/// these; the betas a feature in the body calls for are added from the body
/// as for any client (`hygiene`).
const MAIN_LOOP_BETAS: &str = "claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14,context-management-2025-06-27,prompt-caching-scope-2026-01-05,tool-provenance-2026-10-26";
/// The Claude Code release used for request shaping and client identification.
pub const CLI_VERSION: &str = "2.1.358";
pub const CLI_USER_AGENT: &str = "claude-cli/2.1.358 (external, cli)";
/// The `@anthropic-ai/claude-agent-sdk` release that bundles `CLI_VERSION`
/// (npm 0.3.358 pins Claude Code 2.1.358). The SDK spawns that CLI with
/// `CLAUDE_CODE_ENTRYPOINT=sdk-ts` and `CLAUDE_AGENT_SDK_VERSION` set.
pub const AGENT_SDK_VERSION: &str = "0.3.358";
/// What the CLI's `wU` builds under the TypeScript Agent SDK.
pub const AGENT_SDK_USER_AGENT: &str = "claude-cli/2.1.358 (external, sdk-ts, agent-sdk/0.3.358)";
/// The profile and roles calls use the CLI's axios client with this agent.
const PROFILE_USER_AGENT: &str = "claude-code/2.1.358";
pub const ANTHROPIC_VERSION: &str = gproxy_protocol::claude::API_VERSION;
/// The CLI posts to the token endpoint through axios (2.1.318 capture).
const TOKEN_USER_AGENT: &str = "axios/1.15.2";
/// Grant-error description for a suspended account. The CLI keeps the refresh
/// token for an appeal instead of discarding it (2.1.302 `NUr`).
const ACCOUNT_ON_HOLD: &str = "account_on_hold";
/// Optional scopes a refresh preserves when the credential already has them.
const PRESERVED_SCOPES: &[&str] = &[
    "user:projects:read",
    "user:projects:write",
    "user:privacy_consents:write",
];
const LOGIN_REFRESH_LIFETIME_SECS: i64 = 30 * 24 * 60 * 60;
/// The login variant `claude setup-token` runs: an inference-only grant whose
/// access token lives a year and comes without a refresh token.
pub const SETUP_TOKEN_VARIANT: &str = "setup_token";
/// The ordinary interactive login (`claude /login`), and the default.
pub const CLAUDE_AI_VARIANT: &str = "claude_ai";
/// The one scope `setup-token` asks for (CLI 2.1.337 `jD`).
pub const SETUP_TOKEN_SCOPE: &str = "user:inference";
/// The lifetime `setup-token` requests in the exchange (CLI 2.1.337 `tXe`).
pub const SETUP_TOKEN_LIFETIME_SECS: i64 = 365 * 24 * 60 * 60;
/// The stored type of a long-lived token, pasted or minted by the
/// `setup_token` login: `{"api_key": "sk-ant-oat01-..."}`. It is still a
/// subscription bearer, not a Console API key.
pub const LONG_LIVED_KIND: &str = "api_key";
/// The prefix of a Claude.ai OAuth access token.
const OAUTH_TOKEN_PREFIX: &str = "sk-ant-oat";
/// The prefix of a Console API key, which belongs to the `claudeapi` channel.
const CONSOLE_KEY_PREFIX: &str = "sk-ant-api";
const DEFAULT_EXPIRES_IN_SECS: i64 = 3600;
/// Twenty-minute buckets for the derived session id (v3 `auth.rs`).
const SESSION_WINDOW_MS: i64 = 20 * 60 * 1000;

/// Provider `config` JSON understood by this channel. Unknown keys are ignored.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct ClaudecodeConfig {
    pub authorize_url: String,
    pub token_url: String,
    /// Static headers added to every backend request.
    pub headers: BTreeMap<String, String>,
    /// Place `cache_control` where a client embeds a magic cache string in
    /// Messages and count_tokens bodies (`channels::shared::cache`). Off by
    /// default; the strings are stripped either way.
    pub enable_claude_magic_cache: bool,
    /// Server-side fallback when a Messages request supplies none.
    pub fallback_mode: FallbackMode,
    /// Ordered fallback models; at most three are sent.
    pub fallback_models: Vec<String>,
    /// Which first-party client the requests present as.
    pub client_identity: ClientIdentity,
    /// Place the CLI's identity system block (`You are Claude Code, ...` or
    /// the Agent SDK's) after the billing block, matching its entrypoint.
    /// Off by default: the client's system blocks are left as sent.
    pub identity_system_block: bool,
}

/// The first-party client the channel presents as. Both run the same CLI
/// binary over the same OAuth token; they differ only in the user agent's
/// entrypoint, the billing block's `cc_entrypoint` and turn fields, and the
/// identity system block (2.1.316 `wU`, `p7n`; `captures/` holds both). The
/// billing checksum (`cch`), `cc_version` suffix and `metadata.user_id` do
/// not depend on the entrypoint.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientIdentity {
    /// The interactive Claude Code CLI (`cli`). A client's own valid CLI
    /// user agent and billing entrypoint are kept.
    #[default]
    Cli,
    /// The Claude Agent SDK (`sdk-*`). Only an Agent SDK user agent from
    /// the client is kept; the billing block follows it.
    AgentSdk,
}

impl ClientIdentity {
    fn default_user_agent(self) -> &'static str {
        match self {
            Self::Cli => CLI_USER_AGENT,
            Self::AgentSdk => AGENT_SDK_USER_AGENT,
        }
    }

    fn of(provider: ProviderView<'_>) -> Self {
        ClaudecodeConfig::from_view(provider)
            .map(|config| config.client_identity)
            .unwrap_or_default()
    }

    /// The user agent to send: the client's when it is a valid CLI agent
    /// this identity accepts, otherwise the identity's own.
    fn user_agent(self, client: Option<&str>) -> &str {
        client
            .filter(|value| {
                parse_cli_user_agent(value).is_some_and(|ua| match self {
                    Self::Cli => true,
                    Self::AgentSdk => {
                        ua.agent_sdk && matches!(ua.entrypoint, "sdk-ts" | "sdk-py" | "sdk-cli")
                    }
                })
            })
            .unwrap_or(self.default_user_agent())
    }

    /// The `cc_entrypoint` the billing block must carry, when the identity
    /// forces one: the entrypoint of the user agent actually sent.
    fn forced_entrypoint(self, user_agent: &str) -> Option<&str> {
        match self {
            Self::Cli => None,
            Self::AgentSdk => parse_cli_user_agent(user_agent).map(|ua| ua.entrypoint),
        }
    }
}

impl Default for ClaudecodeConfig {
    fn default() -> Self {
        Self {
            authorize_url: DEFAULT_AUTHORIZE_URL.into(),
            token_url: DEFAULT_TOKEN_URL.into(),
            headers: BTreeMap::new(),
            enable_claude_magic_cache: false,
            fallback_mode: FallbackMode::Off,
            fallback_models: Vec::new(),
            client_identity: ClientIdentity::Cli,
            identity_system_block: false,
        }
    }
}

impl ClaudecodeConfig {
    pub fn from_view(provider: ProviderView<'_>) -> Result<Self, UpstreamError> {
        serde_json::from_value(provider.config.clone())
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Claudecode;

/// Ordinary API requests use wreq without an emulation profile.
pub fn default_connection() -> ConnectionConfig {
    ConnectionConfig {
        backend: Backend::Wreq,
        emulation: None,
        gzip: true,
        brotli: true,
        deflate: true,
        zstd: true,
        ..ConnectionConfig::default()
    }
}

fn invalid_config(message: impl Into<String>) -> UpstreamError {
    UpstreamError::InvalidConfig(message.into())
}

fn invalid_response(message: impl Into<String>) -> UpstreamError {
    UpstreamError::InvalidResponse(message.into())
}

fn header_value(value: &str) -> Result<HeaderValue, UpstreamError> {
    HeaderValue::from_str(value).map_err(|_| UpstreamError::InvalidCredential)
}

fn base_url(provider: ProviderView<'_>) -> String {
    provider
        .base_url
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .unwrap_or(DEFAULT_BASE_URL)
        .trim_end_matches('/')
        .to_owned()
}

pub(super) fn unix_now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// A public account fact: host metadata first, then the secret's
/// `provider_fields`, then the v3 flat secret layout.
fn fact<'a>(credential: &CredentialView<'a>, name: &str) -> Option<&'a str> {
    non_empty(credential.metadata.get(name))
        .or_else(|| {
            non_empty(
                credential
                    .secret
                    .pointer(&format!("/provider_fields/{name}")),
            )
        })
        .or_else(|| non_empty(credential.secret.get(name)))
}

/// The stable device id the CLI reports in `metadata.user_id`; derived once
/// from the account (or, before a profile is known, the tokens) exactly as v3
/// `auth.rs` did, so an existing credential keeps its id.
fn derive_device_id(fields: &BTreeMap<String, Value>, secret: &Value) -> String {
    let seed = non_empty(fields.get("account_uuid"))
        .or_else(|| non_empty(secret.get("account_uuid")))
        .or_else(|| non_empty(secret.get("refresh_token")))
        .or_else(|| non_empty(secret.get("access_token")))
        .or_else(|| non_empty(secret.get("api_key")))
        .unwrap_or_default();
    hex(Sha256::digest(format!("claudecode-device:{seed}").as_bytes()).as_slice())
}

/// Facts about the account from the secret and the host-persisted metadata.
struct Account<'a> {
    access_token: &'a str,
    device_id: String,
    account_uuid: Option<String>,
}

fn account<'a>(credential: &CredentialView<'a>) -> Result<Account<'a>, UpstreamError> {
    // A long-lived token is stored as `api_key` and sent the same way.
    let access_token = non_empty(credential.secret.get("access_token"))
        .or_else(|| non_empty(credential.secret.get("api_key")))
        .ok_or(UpstreamError::InvalidCredential)?;
    let account_uuid = fact(credential, "account_uuid").map(str::to_owned);
    let device_id = fact(credential, "device_id")
        .map(str::to_owned)
        .unwrap_or_else(|| derive_device_id(&BTreeMap::new(), credential.secret));
    Ok(Account {
        access_token,
        device_id,
        account_uuid,
    })
}

/// A v4 session id: the client's own when it sends one, otherwise a UUID
/// derived from the device and a twenty-minute window (v3 `auth.rs`).
fn session_id(device_id: &str, explicit: Option<&str>) -> String {
    if let Some(explicit) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return explicit.to_owned();
    }
    let window = unix_now_ms() / SESSION_WINDOW_MS;
    derived_uuid(&format!("claudecode-session:{device_id}:{window}"))
}

/// A stable, UUID-shaped id from a seed: the first sixteen SHA-256 bytes
/// with the version and variant bits of a random UUID.
pub(super) fn derived_uuid(seed: &str) -> String {
    let digest = Sha256::digest(seed);
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid_v4(bytes)
}

fn uuid_v4(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{}-{}-{}-{}-{}",
        hex(&bytes[..4]),
        hex(&bytes[4..6]),
        hex(&bytes[6..8]),
        hex(&bytes[8..10]),
        hex(&bytes[10..])
    )
}

/// The client's own session id, either spelling the CLI has used.
fn explicit_session<'a>(
    headers: &'a HeaderMap,
    allowlist: Option<&HeaderAllowlist>,
) -> Option<&'a str> {
    client_header(headers, allowlist, "x-claude-code-session-id")
        .or_else(|| client_header(headers, allowlist, "session_id"))
}

/// Where a session's last upstream `request-id` lives in channel state.
fn prev_req_key(session: &str) -> String {
    format!("session:{session}:prev_req")
}

// --------------------------------------------------------------- headers

/// The lower-priority usage lane the CLI retired in 2.1.346. The channel no
/// longer offers it, but still strips the header so a client cannot smuggle
/// the retired mode onto an api.anthropic.com call.
pub(super) const USAGE_LIMIT_HEADER: &str = "anthropic-usage-limit";

/// What the Claude Code CLI itself sends and the channel reads as hints (its
/// beta list, session id in either spelling, its user agent). A provider
/// allow-list never hides these from the channel.
pub const CLI_HEADERS: ChannelHeaders = ChannelHeaders {
    names: &[
        "anthropic-beta",
        "x-claude-code-session-id",
        "x-claude-code-request-class",
        "x-claude-1p-request-class",
        "session_id",
        "user-agent",
    ],
    prefixes: &[],
};

/// Headers the channel sets itself; a client cannot supply them. Cookies are
/// claude.ai identity and never belong on an api.anthropic.com call.
const CHANNEL_HEADERS: &[&str] = &[
    USAGE_LIMIT_HEADER,
    "anthropic-version",
    "anthropic-beta",
    "anthropic-dangerous-direct-browser-access",
    "x-app",
    "x-claude-code-session-id",
    "x-claude-code-request-class",
    "x-claude-1p-request-class",
    "session_id",
    "user-agent",
    "accept",
    "accept-encoding",
    "x-stainless-arch",
    "x-stainless-lang",
    "x-stainless-os",
    "x-stainless-package-version",
    "x-stainless-retry-count",
    "x-stainless-runtime",
    "x-stainless-runtime-version",
    "x-stainless-timeout",
    "cookie",
];

/// The CLI's static identity headers (captured in
/// `samples/claude-code-2.1.252/messages-oauth-wire.json`, v3 `auth.rs`).
const STATIC_HEADERS: &[(&str, &str)] = &[
    ("anthropic-dangerous-direct-browser-access", "true"),
    ("x-app", "cli"),
    ("x-stainless-retry-count", "0"),
    ("x-stainless-timeout", "600"),
    ("x-stainless-lang", "js"),
    ("x-stainless-package-version", "0.128.0"),
    ("x-stainless-runtime", "node"),
    ("x-stainless-runtime-version", "v26.12.1"),
];

#[cfg(target_arch = "wasm32")]
fn stainless_os() -> &'static str {
    "Linux"
}

#[cfg(not(target_arch = "wasm32"))]
fn stainless_os() -> &'static str {
    match std::env::consts::OS {
        "ios" => "iOS",
        "android" => "Android",
        "macos" => "MacOS",
        "windows" => "Windows",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        "linux" => "Linux",
        _ => "Unknown",
    }
}

#[cfg(target_arch = "wasm32")]
fn stainless_arch() -> &'static str {
    "x64"
}

#[cfg(not(target_arch = "wasm32"))]
fn stainless_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x32",
        "arm" => "arm",
        _ => "unknown",
    }
}

struct CliUserAgent<'a> {
    entrypoint: &'a str,
    agent_sdk: bool,
}

/// A client user agent is honoured only when it is the impersonated CLI
/// version in the CLI's `wU` grammar (v3 `auth.rs`): `claude-cli/{version} (external, {entrypoint}`,
/// then optionally `, agent-sdk/{x.y.z}`, `, client-app/{app}` and
/// `, workload/{token}` in that order, then `)`.
fn parse_cli_user_agent(value: &str) -> Option<CliUserAgent<'_>> {
    let token = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    let inner = value
        .strip_prefix("claude-cli/")?
        .strip_prefix(CLI_VERSION)?
        .strip_prefix(" (external, ")?
        .strip_suffix(')')?;
    let mut parts = inner.split(", ");
    let entrypoint = parts.next().filter(|value| token(value))?;
    let mut agent_sdk = false;
    let mut rank = 0;
    for part in parts {
        let (name, value) = part.split_once('/')?;
        let (next, valid) = match name {
            "agent-sdk" => (
                1,
                value.split('.').count() == 3
                    && value.split('.').all(|n| {
                        (1..=8).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
                    }),
            ),
            "client-app" => (
                2,
                (1..=64).contains(&value.len())
                    && value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b'-' | b'_' | b'.' | b'@' | b'/')
                    }),
            ),
            "workload" => (3, token(value)),
            _ => return None,
        };
        if next <= rank || !valid {
            return None;
        }
        rank = next;
        agent_sdk |= next == 1;
    }
    Some(CliUserAgent {
        entrypoint,
        agent_sdk,
    })
}

/// `oauth-2025-04-20` first, or second after the agent marker as the CLI has
/// it, then every other beta already on the request.
fn merge_beta(headers: &HeaderMap) -> String {
    let mut values = vec![OAUTH_BETA];
    let existing = headers
        .get("anthropic-beta")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    for value in existing.split(',').map(str::trim).filter(|v| !v.is_empty()) {
        if !values.contains(&value) {
            values.push(value);
        }
    }
    if values.get(1) == Some(&AGENT_BETA) {
        values.swap(0, 1);
    }
    values.join(",")
}

/// Headers every Messages-API call carries: bearer token, the OAuth beta
/// merged ahead of the request's betas, the CLI identity set and any static
/// config headers.
fn apply_headers(
    headers: &mut HeaderMap,
    config: &ClaudecodeConfig,
    access_token: &str,
    session_id: &str,
    user_agent: &str,
) -> Result<(), UpstreamError> {
    headers.insert(
        header::AUTHORIZATION,
        header_value(&format!("Bearer {access_token}"))?,
    );
    headers.insert(
        HeaderName::from_static("anthropic-version"),
        HeaderValue::from_static(ANTHROPIC_VERSION),
    );
    let beta = merge_beta(headers);
    headers.insert(
        HeaderName::from_static("anthropic-beta"),
        header_value(&beta)?,
    );
    for (name, value) in STATIC_HEADERS {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    headers.insert(
        HeaderName::from_static("x-claude-code-session-id"),
        header_value(session_id)?,
    );
    headers.insert(
        HeaderName::from_static("x-stainless-os"),
        HeaderValue::from_static(stainless_os()),
    );
    headers.insert(
        HeaderName::from_static("x-stainless-arch"),
        HeaderValue::from_static(stainless_arch()),
    );
    headers.insert(header::USER_AGENT, header_value(user_agent)?);
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, deflate, br, zstd"),
    );
    for (name, value) in &config.headers {
        headers.insert(
            HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| invalid_config(format!("header `{name}`")))?,
            HeaderValue::from_str(value).map_err(|_| invalid_config(format!("header `{name}`")))?,
        );
    }
    Ok(())
}

// --------------------------------------------------------------- prepare

fn is_messages(operation: Operation) -> bool {
    matches!(
        operation,
        Operation::GenerateContent | Operation::StreamGenerateContent
    )
}

fn unsupported(operation: Operation) -> UpstreamError {
    UpstreamError::UnsupportedOperation(gproxy_protocol::OperationKey {
        operation,
        dialect: Dialect::Claude,
    })
}

/// The native path (v3 `prepare.rs`). The client's `/v1/models/{model}`
/// path is kept for GetModel because the model id lives only there.
fn operation_path(operation: Operation, request_path: &str) -> Result<String, UpstreamError> {
    Ok(match operation {
        Operation::ListModels => "/v1/models".into(),
        Operation::GetModel => {
            let model = request_path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|segment| !segment.is_empty())
                .ok_or_else(|| unsupported(operation))?;
            format!("/v1/models/{model}")
        }
        Operation::CountTokens => "/v1/messages/count_tokens".into(),
        Operation::GenerateContent | Operation::StreamGenerateContent => "/v1/messages".into(),
        other => return Err(unsupported(other)),
    })
}

/// Client query minus any `key` credential, with `beta=true` in front for
/// Messages and count_tokens as the CLI sends it (v3 `prepare.rs`).
fn query(source: Option<String>, operation: Operation) -> Option<String> {
    let mut kept = source
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some("key"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if (is_messages(operation) || operation == Operation::CountTokens)
        && !kept
            .iter()
            .any(|pair| pair.split('=').next() == Some("beta"))
    {
        kept.insert(0, "beta=true".into());
    }
    (!kept.is_empty()).then(|| kept.join("&"))
}

fn client_header<'a>(
    headers: &'a HeaderMap,
    allowlist: Option<&HeaderAllowlist>,
    name: &'static str,
) -> Option<&'a str> {
    let name = HeaderName::from_static(name);
    if allowlist.is_some_and(|list| !list.allows(&name)) {
        return None;
    }
    headers.get(&name)?.to_str().ok()
}

impl UpstreamKind for Claudecode {
    fn id(&self) -> &'static str {
        ID
    }

    fn default_connection(&self) -> Option<ConnectionConfig> {
        Some(default_connection())
    }

    fn validate_credential_secret(&self, secret: &Value) -> Result<(), UpstreamError> {
        if let Some(key) = non_empty(secret.get("api_key")) {
            return validate_long_lived(key);
        }
        if non_empty(secret.get("access_token")).is_some()
            || non_empty(secret.get("refresh_token")).is_some()
        {
            Ok(())
        } else {
            Err(UpstreamError::InvalidCredential)
        }
    }

    /// A long-lived token's expiry is not readable from the token; the
    /// operator's value (or none) stands.
    fn initial_credential_expiry(&self, secret: &Value) -> Option<i64> {
        if non_empty(secret.get("api_key")).is_some() {
            None
        } else if non_empty(secret.get("access_token")).is_none() {
            Some(0)
        } else {
            secret.get("expires_at_ms").and_then(Value::as_i64)
        }
    }

    fn credential_refresh(&self) -> Option<&dyn CredentialRefresh> {
        Some(self)
    }

    fn oauth_authorization_code(&self) -> Option<&dyn OAuthAuthorizationCode> {
        Some(self)
    }

    fn credential_kinds(&self) -> Vec<&'static str> {
        vec!["oauth", LONG_LIVED_KIND]
    }

    /// `/login` and `setup-token`: the same PKCE flow, one refreshable and
    /// one a year-long inference-only token.
    fn login_variants(&self) -> Vec<LoginVariant> {
        vec![
            LoginVariant {
                id: CLAUDE_AI_VARIANT,
                label: "Claude account",
                mode: LoginMode::AuthorizationCode,
            },
            LoginVariant {
                id: SETUP_TOKEN_VARIANT,
                label: "Long-lived token (1 year)",
                mode: LoginMode::AuthorizationCode,
            },
        ]
    }

    /// A `setup_token` login is kept in the pasted shape, so both ways of
    /// adding a long-lived token make the same row.
    fn acquired_credential(
        &self,
        variant: Option<&str>,
        credential: OAuthCredential,
    ) -> AcquiredCredential {
        if variant != Some(SETUP_TOKEN_VARIANT) {
            return credential.into();
        }
        AcquiredCredential {
            secret: json!({ "api_key": credential.access_token }),
            expires_at_ms: credential.expires_at_ms,
            metadata: Value::Object(credential.provider_fields.into_iter().collect()),
            auth_kind: Some(LONG_LIVED_KIND.to_owned()),
        }
    }
}

/// A long-lived token is a Claude.ai OAuth access token. A Console key
/// pasted here would 401 on every request, so it is refused with the
/// channel it belongs to.
fn validate_long_lived(key: &str) -> Result<(), UpstreamError> {
    if key.starts_with(CONSOLE_KEY_PREFIX) {
        return Err(UpstreamError::InvalidRequest(
            "this is an Anthropic Console API key; add it to a claudeapi provider".into(),
        ));
    }
    if !key.starts_with(OAUTH_TOKEN_PREFIX) || key.chars().any(char::is_whitespace) {
        return Err(UpstreamError::InvalidRequest(
            "expected a long-lived token from `claude setup-token` (sk-ant-oat...)".into(),
        ));
    }
    Ok(())
}

/// Whether the credential is a long-lived inference-only token, which has
/// no refresh token and no access to the profile or usage endpoints.
pub(super) fn is_long_lived(credential: &CredentialView<'_>) -> bool {
    credential.auth_kind == LONG_LIVED_KIND
}

impl BaseChannel for Claudecode {
    /// A Claude.ai subscription through the CLI: PKCE login, a refreshable
    /// token, unified rate-limit windows, and the CLI's own non-protocol
    /// endpoints.
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Claude Code (Claude.ai)",
            credential_kinds: self.credential_kinds(),
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::AuthorizationCode],
            capabilities: ChannelCapabilities {
                refresh: true,
                quota_query: true,
                quota_reset: true,
                services: true,
                paid_usage: true,
                ..Default::default()
            },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Anthropic API origin; defaults to https://api.anthropic.com. Provider column, not config JSON.",
                ).with_placeholder(DEFAULT_BASE_URL),
                ConfigKey::optional(
                    "authorize_url",
                    ConfigKeyKind::String,
                    "OAuth authorization endpoint for the browser step.",
                ).with_placeholder(DEFAULT_AUTHORIZE_URL),
                ConfigKey::optional(
                    "token_url",
                    ConfigKeyKind::String,
                    "OAuth token endpoint used by the code exchange and by refresh.",
                ).with_placeholder(DEFAULT_TOKEN_URL),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static headers added to every backend request.",
                ),
                ConfigKey::optional(
                    "fallback_mode",
                    ConfigKeyKind::String,
                    "Server-side fallback for Messages requests that name none: off (default), default, or models.",
                ),
                ConfigKey::optional(
                    "fallback_models",
                    ConfigKeyKind::Json,
                    "The ordered chain fallback_mode models installs; at most three are sent.",
                ),
                ConfigKey::optional(
                    "enable_claude_magic_cache",
                    ConfigKeyKind::Bool,
                    "Turn a client's magic cache string in a Messages or count_tokens body into cache_control.",
                ),
                ConfigKey::optional(
                    "client_identity",
                    ConfigKeyKind::String,
                    "Client to present as: cli (default, interactive Claude Code) or agent_sdk (Claude Agent SDK: an sdk-* user agent and SDK billing turn fields).",
                ),
                ConfigKey::optional(
                    "identity_system_block",
                    ConfigKeyKind::Bool,
                    "Place the client's identity system block after the billing block: Claude Code's for cli, the Agent SDK's for sdk-* entrypoints. Off by default.",
                ),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent
            | Operation::StreamGenerateContent
            | Operation::CountTokens
            | Operation::ListModels
            | Operation::GetModel => vec![Dialect::Claude],
            _ => Vec::new(),
        }
    }

    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        self.prepare_with(ctx, None, None)
    }

    /// Messages calls read and record the session's previous `request-id`
    /// around the plain HTTP path, so the billing block can carry
    /// `cc_prev_req` like the CLI does.
    fn generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(self.messages_http(Operation::GenerateContent, context))
    }

    fn stream_generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(self.messages_http(Operation::StreamGenerateContent, context))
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

impl Claudecode {
    fn prepare_with(
        &self,
        ctx: PrepareContext<'_>,
        prev_req: Option<&str>,
        prev_msg: Option<Option<&str>>,
    ) -> Result<http::Request<HttpBody>, UpstreamError> {
        let config = ClaudecodeConfig::from_view(ctx.provider)?;
        let account = account(&ctx.credential)?;
        let operation = ctx.operation.operation;
        let allowlist = HeaderAllowlist::from_view_for(ctx.provider, CLI_HEADERS)?;
        let WireRequest {
            method,
            path,
            query: source_query,
            headers: source,
            body,
        } = ctx.request;

        let url = match ctx.endpoint_override {
            Some(url) => url.to_owned(),
            None => format!(
                "{}{}",
                base_url(ctx.provider),
                operation_path(operation, &path)?
            ),
        };
        let uri = match query(source_query, operation) {
            Some(q) if url.contains('?') => format!("{url}&{q}"),
            Some(q) => format!("{url}?{q}"),
            None => url,
        };

        // Hints the client may give: its session id, its CLI user agent and
        // its own beta list.
        let session = session_id(
            &account.device_id,
            explicit_session(&source, allowlist.as_ref()),
        );
        let user_agent = config.client_identity.user_agent(client_header(
            &source,
            allowlist.as_ref(),
            "user-agent",
        ));
        let client_beta = client_header(&source, allowlist.as_ref(), "anthropic-beta")
            .and_then(|value| HeaderValue::from_str(value).ok());
        let mut headers = forwardable(&source, allowlist.as_ref(), CHANNEL_HEADERS);
        // 2.1.326 distinguishes first-party main, blocking-subagent, background-task,
        // summary-extraction and followup-generation calls. Keep native hints;
        // only an ordinary synthesized request can be labeled main here.
        if is_messages(operation) {
            for name in ["x-claude-code-request-class", "x-claude-1p-request-class"] {
                if let Some(value) = source.get(name) {
                    headers.insert(name, value.clone());
                }
            }
            if !headers.contains_key("x-claude-1p-request-class")
                && headers
                    .get("x-claude-code-request-class")
                    .is_none_or(|class| class == "main")
            {
                headers.insert(
                    "x-claude-1p-request-class",
                    HeaderValue::from_static("main"),
                );
                headers.insert(
                    "x-claude-code-request-class",
                    HeaderValue::from_static("main"),
                );
            }
        }

        match client_beta {
            Some(beta) => {
                headers.insert(HeaderName::from_static("anthropic-beta"), beta);
            }
            None if is_messages(operation) => {
                headers.insert(
                    HeaderName::from_static("anthropic-beta"),
                    HeaderValue::from_static(MAIN_LOOP_BETAS),
                );
            }
            None => {}
        }

        let body = match body {
            HttpBody::Bytes(bytes) if is_messages(operation) => {
                match hygiene::json_object(&bytes) {
                    Some(mut value) => {
                        let caller = first_party::caller(&value, &source);
                        claude_images::fit(&mut value, false);
                        hygiene::messages(
                            &mut value,
                            &mut headers,
                            config.enable_claude_magic_cache,
                        );
                        claude_fallback::fallbacks(
                            &mut value,
                            &mut headers,
                            &config.fallback_mode,
                            &config.fallback_models,
                        );
                        hygiene::inject_billing(
                            &mut value,
                            hygiene::UserId {
                                device_id: &account.device_id,
                                account_uuid: account.account_uuid.as_deref().unwrap_or_default(),
                                session: &session,
                            },
                            prev_req,
                            config.client_identity.forced_entrypoint(user_agent),
                            config.identity_system_block,
                            caller,
                        );
                        if first_party::is_host(&uri) {
                            first_party::complete(&mut value, &mut headers, caller, prev_msg)?;
                        }
                        HttpBody::Bytes(Bytes::from(cch::serialize(&value)))
                    }
                    None => HttpBody::Bytes(bytes),
                }
            }
            HttpBody::Bytes(bytes) if operation == Operation::CountTokens => {
                if let Some(value) = hygiene::json_object(&bytes) {
                    hygiene::count_tokens(&value, &mut headers);
                }
                // Rewritten only when a magic cache string is present.
                HttpBody::Bytes(cache::shape(
                    bytes,
                    config
                        .enable_claude_magic_cache
                        .then_some(cache::Rules::Claude),
                ))
            }
            other => other,
        };

        apply_headers(
            &mut headers,
            &config,
            account.access_token,
            &session,
            user_agent,
        )?;
        let mut builder = http::Request::builder().method(method).uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        builder
            .body(body)
            .map_err(|error| invalid_config(error.to_string()))
    }

    async fn messages_http(
        &self,
        operation: Operation,
        ctx: OperationContext<'_>,
    ) -> Result<WireResponse<HttpBody>, UpstreamError> {
        let account = account(&ctx.credential)?;
        let allowlist = HeaderAllowlist::from_view_for(ctx.provider, CLI_HEADERS)?;
        let session = session_id(
            &account.device_id,
            explicit_session(&ctx.request.headers, allowlist.as_ref()),
        );
        let key = prev_req_key(&session);
        // A host without channel state simply never carries `cc_prev_req`.
        let previous = ctx.state.get(&key).await.ok().flatten();
        let prev_req = previous
            .as_ref()
            .and_then(|entry| std::str::from_utf8(&entry.payload).ok())
            .filter(|value| hygiene::is_request_id(value))
            .map(str::to_owned);
        let message_key = first_party::message_key(&session, &ctx.request.body, &ctx.request.headers);
        let turn = first_party::is_turn(&ctx.request.body, &ctx.request.headers);
        let prev_msg = match &message_key {
            Some(key) => Some(
                ctx.state
                    .get(key)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|entry| String::from_utf8(entry.payload.to_vec()).ok()),
            ),
            None => None,
        };
        let request = self.prepare_with(
            PrepareContext {
                provider: ctx.provider,
                credential: ctx.credential,
                operation: OperationKey {
                    operation,
                    dialect: ctx.dialect,
                },
                request: ctx.request,
                endpoint_override: ctx.endpoint_override,
            },
            prev_req.as_deref(),
            prev_msg.as_ref().map(Option::as_deref),
        )?;
        let mut response = ctx.client.as_ref().send(request).await?;
        let request_id = response
            .headers
            .get("request-id")
            .and_then(|value| value.to_str().ok())
            .filter(|value| hygiene::is_request_id(value));
        if let Some(request_id) = request_id.filter(|_| turn)
            && prev_req.as_deref() != Some(request_id)
        {
            // Losing the race to a concurrent call in the same session, or a
            // host without state, only loses one `cc_prev_req`.
            let _ = ctx
                .state
                .compare_exchange(
                    &key,
                    previous.map(|entry| entry.version),
                    Some(StateWrite {
                        payload: Bytes::copy_from_slice(request_id.as_bytes()),
                        expires_at: Some(prev_expires_at()),
                    }),
                )
                .await;
        }
        if let Some(key) = message_key
            && response.status.is_success()
        {
            response.body = first_party::remember(ctx.state.clone(), key, response.body).await;
        }
        Ok(response)
    }
}

fn prev_expires_at() -> std::time::SystemTime {
    std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis(
            u64::try_from(unix_now_ms() + hygiene::PREV_REQ_TTL_MS).unwrap_or(0),
        )
}

async fn store(state: &dyn UpstreamState, key: &str, value: String) {
    let Ok(entry) = state.get(key).await else {
        return;
    };
    let _ = state
        .compare_exchange(
            key,
            entry.map(|entry| entry.version),
            Some(StateWrite {
                payload: Bytes::from(value),
                expires_at: Some(prev_expires_at()),
            }),
        )
        .await;
}

// ---------------------------------------------------------------- tokens

pub(super) async fn read_body(body: HttpBody) -> Result<Bytes, UpstreamError> {
    crate::channel::read_body(body).await
}

pub(super) async fn send(
    client: &dyn OutboundClient,
    method: Method,
    url: &str,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
) -> Result<(StatusCode, HeaderMap, Bytes), UpstreamError> {
    let mut builder = http::Request::builder().method(method).uri(url);
    if let Some(map) = builder.headers_mut() {
        *map = headers;
    }
    let request = builder
        .body(HttpBody::Bytes(body.map(Bytes::from).unwrap_or_default()))
        .map_err(|error| invalid_config(error.to_string()))?;
    let WireResponse {
        status,
        headers,
        body,
    } = client.send(request).await?;
    Ok((status, headers, read_body(body).await?))
}

/// Token endpoint headers as axios sends them in CLI 2.1.318.
fn token_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static(TOKEN_USER_AGENT),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, compress, deflate, br"),
    );
    headers
}

/// A JSON object of string fields in the given order; `json!` would sort the
/// keys, while the CLI sends them in insertion order.
fn ordered_json(fields: &[(&str, &str)]) -> Vec<u8> {
    let body = fields
        .iter()
        .map(|(name, value)| format!("{}:{}", Value::from(*name), Value::from(*value)))
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{body}}}").into_bytes()
}

/// Percent-encode a query or form component; spaces become `%20` (v3
/// `shared/http.rs`), so the space-separated scope survives both uses.
pub(super) fn encode_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            output.push(char::from(byte));
        } else {
            output.push('%');
            output.push(char::from(HEX[usize::from(byte >> 4)]));
            output.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    output
}

pub(super) fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{}={}", encode_component(name), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

#[derive(Deserialize)]
pub(super) struct TokenResponse {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub expires_in: Option<i64>,
    /// Sent by the token endpoint on refresh (CLI 2.1.252 route inventory).
    pub refresh_token_expires_in: Option<i64>,
    pub scope: Option<String>,
    /// Account facts the token endpoint returns with the tokens; the CLI
    /// falls back to them when the profile is unavailable.
    pub account: Option<TokenAccount>,
    pub organization: Option<TokenOrganization>,
}

#[derive(Deserialize)]
pub(super) struct TokenAccount {
    pub uuid: Option<String>,
    pub email_address: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct TokenOrganization {
    pub uuid: Option<String>,
}

fn expiry_ms(seconds: Option<i64>, default: Option<i64>) -> Option<i64> {
    seconds
        .or(default)
        .map(|secs| unix_now_ms().saturating_add(secs.max(0).saturating_mul(1000)))
}

/// A credential from a token response. `refresh_token` and `scopes` fall
/// back to what the previous secret had; `fields` are the account facts.
pub(super) fn credential_from_tokens(
    tokens: TokenResponse,
    previous_refresh: Option<String>,
    previous_scopes: Vec<String>,
    mut fields: BTreeMap<String, Value>,
) -> Result<OAuthCredential, UpstreamError> {
    let access_token = tokens
        .access_token
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| invalid_response("token response has no access_token"))?;
    let refresh_token = tokens
        .refresh_token
        .filter(|t| !t.is_empty())
        .or(previous_refresh);
    let scopes = match tokens.scope {
        Some(scope) => scope.split_whitespace().map(str::to_owned).collect(),
        None => previous_scopes,
    };
    let expires_at_ms = expiry_ms(tokens.expires_in, Some(DEFAULT_EXPIRES_IN_SECS));
    let refresh_expires_at_ms = expiry_ms(tokens.refresh_token_expires_in, None);
    for (name, value) in [
        (
            "account_uuid",
            tokens.account.as_ref().and_then(|a| a.uuid.as_deref()),
        ),
        (
            "user_email",
            tokens
                .account
                .as_ref()
                .and_then(|a| a.email_address.as_deref()),
        ),
        (
            "organization_uuid",
            tokens.organization.as_ref().and_then(|o| o.uuid.as_deref()),
        ),
    ] {
        if let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) {
            fields
                .entry(name.into())
                .or_insert_with(|| Value::String(value.into()));
        }
    }
    if !fields.contains_key("device_id") {
        let seed = json!({
            "refresh_token": refresh_token,
            "access_token": access_token,
        });
        fields.insert(
            "device_id".into(),
            Value::String(derive_device_id(&fields, &seed)),
        );
    }
    Ok(OAuthCredential {
        access_token,
        refresh_token,
        id_token: None,
        token_type: Some("Bearer".into()),
        scopes,
        expires_at_ms,
        refresh_expires_at_ms,
        provider_fields: fields,
        provider_secrets: BTreeMap::new(),
    })
}

/// The secret persisted for this channel: the OAuth credential.
pub(super) fn secret_json(credential: &OAuthCredential) -> Result<Value, UpstreamError> {
    serde_json::to_value(credential).map_err(|e| invalid_response(e.to_string()))
}

/// Public account facts from `GET {base}/api/oauth/profile` (v3
/// `account.rs`). Best effort: a failure leaves the fields untouched.
pub(super) async fn enrich_profile(
    client: &dyn OutboundClient,
    base: &str,
    access_token: &str,
    fields: &mut BTreeMap<String, Value>,
) {
    let mut headers = HeaderMap::new();
    let Ok(bearer) = header_value(&format!("Bearer {access_token}")) else {
        return;
    };
    headers.insert(header::AUTHORIZATION, bearer);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, compress, deflate, br"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // axios with the CLI's own user agent (2.1.318 capture).
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static(PROFILE_USER_AGENT),
    );
    let Ok((status, _, bytes)) = send(
        client,
        Method::GET,
        &format!("{base}/api/oauth/profile"),
        headers,
        None,
    )
    .await
    else {
        return;
    };
    if !status.is_success() {
        return;
    }
    let Ok(profile) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    merge_profile(fields, &profile);
}

fn merge_profile(fields: &mut BTreeMap<String, Value>, profile: &Value) {
    let account = profile.get("account");
    let organization = profile.get("organization");
    let strings = [
        ("user_email", account.and_then(|v| v.get("email"))),
        ("account_uuid", account.and_then(|v| v.get("uuid"))),
        (
            "organization_uuid",
            organization.and_then(|v| v.get("uuid")),
        ),
        (
            "organization_type",
            organization.and_then(|v| v.get("organization_type")),
        ),
        (
            "rate_limit_tier",
            organization.and_then(|v| v.get("rate_limit_tier")),
        ),
        ("seat_tier", organization.and_then(|v| v.get("seat_tier"))),
        (
            "billing_type",
            organization.and_then(|v| v.get("billing_type")),
        ),
    ];
    for (name, value) in strings {
        if let Some(value) = non_empty(value) {
            fields.insert(name.into(), Value::String(value.into()));
        }
    }
    if let Some(enabled) = organization
        .and_then(|v| v.get("has_extra_usage_enabled"))
        .and_then(Value::as_bool)
    {
        fields.insert("has_extra_usage_enabled".into(), Value::Bool(enabled));
    }
}

fn previous_fields(secret: &Value) -> BTreeMap<String, Value> {
    let mut fields = BTreeMap::new();
    if let Some(Value::Object(previous)) = secret.get("provider_fields") {
        for (key, value) in previous {
            fields.insert(key.clone(), value.clone());
        }
    }
    // v3 kept these facts flat on the secret.
    for name in [
        "device_id",
        "account_uuid",
        "user_email",
        "organization_uuid",
        "organization_type",
        "rate_limit_tier",
        "seat_tier",
        "billing_type",
    ] {
        if let Some(value) = non_empty(secret.get(name))
            && !fields.contains_key(name)
        {
            fields.insert(name.into(), Value::String(value.into()));
        }
    }
    fields
}

fn previous_scopes(secret: &Value) -> Vec<String> {
    secret
        .get("scopes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The token endpoint's lowercased error code, at `error` (string),
/// `error.code` or `error.type`, and its `error_description`.
fn token_error(body: &[u8]) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return (None, None);
    };
    let code = match value.get("error") {
        Some(Value::String(code)) => Some(code.clone()),
        Some(Value::Object(error)) => error
            .get("code")
            .or_else(|| error.get("type"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    };
    let description = value
        .get("error_description")
        .and_then(Value::as_str)
        .map(str::to_owned);
    (code.map(|c| c.to_ascii_lowercase()), description)
}

/// A failed refresh classified as CLI 2.1.302 does (`nQ`, `NUr`): an
/// `account_on_hold` grant error (400/401/403) and a 400/401 `invalid_grant`
/// are definitive; anything else is a failed attempt the host retries later.
fn refresh_failure(status: StatusCode, body: Bytes) -> UpstreamError {
    let (code, description) = token_error(&body);
    if matches!(status.as_u16(), 400 | 401 | 403)
        && matches!(code.as_deref(), Some("invalid_grant" | "access_denied"))
        && description.as_deref() == Some(ACCOUNT_ON_HOLD)
    {
        return UpstreamError::RefreshRejected(ACCOUNT_ON_HOLD.into());
    }
    if matches!(status.as_u16(), 400 | 401) && code.as_deref() == Some("invalid_grant") {
        return UpstreamError::RefreshRejected("invalid_grant".into());
    }
    UpstreamError::UpstreamResponse { status, body }
}

/// One JSON `refresh_token` grant with the given scope.
async fn request_refresh(
    client: &dyn OutboundClient,
    token_url: &str,
    refresh_token: &str,
    scope: &str,
) -> Result<(StatusCode, Bytes), UpstreamError> {
    let body = ordered_json(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", DEFAULT_CLIENT_ID),
        ("scope", scope),
    ]);
    let (status, _, bytes) =
        send(client, Method::POST, token_url, token_headers(), Some(body)).await?;
    Ok((status, bytes))
}

impl OAuthAuthorizationCode for Claudecode {
    /// `GET https://claude.com/cai/oauth/authorize?code=true&...` with the
    /// full interactive scope (v3 `login.rs`).
    fn authorize<'a>(
        &'a self,
        context: LoginContext<'a>,
        request: AuthorizationRequest<'a>,
    ) -> UpstreamFuture<'a, AuthorizationStart> {
        Box::pin(async move {
            let config = ClaudecodeConfig::from_view(context.provider)?;
            let redirect_uri = if request.redirect_uri.trim().is_empty() {
                DEFAULT_REDIRECT_URI
            } else {
                request.redirect_uri
            };
            let scope = if context.variant == Some(SETUP_TOKEN_VARIANT) {
                SETUP_TOKEN_SCOPE
            } else {
                LOGIN_SCOPE
            };
            let query = form_encode(&[
                ("code", "true"),
                ("client_id", DEFAULT_CLIENT_ID),
                ("response_type", "code"),
                ("redirect_uri", redirect_uri),
                ("scope", scope),
                ("code_challenge", request.code_challenge),
                ("code_challenge_method", "S256"),
                ("state", request.state),
            ]);
            Ok(AuthorizationStart {
                authorize_url: format!("{}?{query}", config.authorize_url.trim_end_matches('?')),
                redirect_uri: redirect_uri.to_owned(),
                // The exchange needs nothing this call learned.
                provider_state: BTreeMap::new(),
            })
        })
    }

    /// JSON `authorization_code` grant at the token endpoint, including the
    /// original `state`, then the profile for account facts (v3 `login.rs`).
    fn exchange<'a>(
        &'a self,
        context: LoginContext<'a>,
        grant: AuthorizationCode<'a>,
    ) -> UpstreamFuture<'a, OAuthCredential> {
        Box::pin(async move {
            let config = ClaudecodeConfig::from_view(context.provider)?;
            let long_lived = context.variant == Some(SETUP_TOKEN_VARIANT);
            let mut body = ordered_json(&[
                ("grant_type", "authorization_code"),
                ("code", grant.code),
                ("redirect_uri", grant.redirect_uri),
                ("client_id", DEFAULT_CLIENT_ID),
                ("code_verifier", grant.code_verifier),
                ("state", grant.state),
            ]);
            if long_lived {
                // `setup-token` appends the lifetime as a number, last.
                body.pop();
                body.extend_from_slice(
                    format!(",\"expires_in\":{SETUP_TOKEN_LIFETIME_SECS}}}").as_bytes(),
                );
            }
            let (status, _, bytes) = send(
                context.client,
                Method::POST,
                &config.token_url,
                token_headers(),
                Some(body),
            )
            .await?;
            if !status.is_success() {
                return Err(UpstreamError::UpstreamResponse {
                    status,
                    body: bytes,
                });
            }
            let mut tokens: TokenResponse =
                serde_json::from_slice(&bytes).map_err(|e| invalid_response(e.to_string()))?;
            if long_lived {
                // No refresh token and no grant deadline: the access token
                // itself carries the year.
                tokens.refresh_token = None;
                tokens.refresh_token_expires_in = None;
            } else if tokens.refresh_token.as_deref().is_none_or(str::is_empty) {
                return Err(invalid_response("token response has no refresh_token"));
            }
            // A hybrid organization may return a settings grant that cannot run inference.
            if let Some(scope) = tokens.scope.as_deref()
                && scope.split_whitespace().any(|s| s == "org:desktop_config")
                && !scope.split_whitespace().any(|s| s == "user:inference")
            {
                return Err(invalid_response(
                    "organization settings login did not grant user:inference",
                ));
            }
            if !long_lived {
                tokens
                    .refresh_token_expires_in
                    .get_or_insert(LOGIN_REFRESH_LIFETIME_SECS);
            }
            let mut credential = credential_from_tokens(tokens, None, Vec::new(), BTreeMap::new())?;
            enrich_profile(
                context.client,
                &base_url(context.provider),
                &credential.access_token,
                &mut credential.provider_fields,
            )
            .await;
            Ok(credential)
        })
    }
}

impl CredentialRefresh for Claudecode {
    // A refresh cannot extend the grant deadline. Only access-token expiry calls for
    // proactive refresh; polling the grant's last day would rotate on every request.
    fn proactive_refresh_reason(
        &self,
        credential: CredentialView<'_>,
        now_ms: i64,
    ) -> Option<RefreshReason> {
        credential
            .expires_at_ms
            .is_some_and(|expires| expires <= now_ms.saturating_add(300_000))
            .then_some(RefreshReason::ProactiveExpiry)
    }

    /// A suspended account keeps its refresh token for an appeal: remember
    /// the rejection for this version only, as the CLI does in memory.
    fn persist_rejection(&self, reason: &str) -> bool {
        reason != ACCOUNT_ON_HOLD
    }

    /// A row left from the removed cookie login (a claude.ai `cookie` and no
    /// refresh token) still counts, so `refresh` can retire it with a reason
    /// the operator sees instead of letting it 401 silently at expiry.
    fn supports(&self, credential: &CredentialView<'_>) -> bool {
        non_empty(credential.secret.get("refresh_token")).is_some()
            || non_empty(credential.secret.get("cookie")).is_some()
    }

    /// JSON `refresh_token` grant with the default scope plus any optional
    /// scopes the credential already holds (v3 `auth.rs`).
    fn refresh<'a>(&'a self, context: RefreshContext<'a>) -> UpstreamFuture<'a, CredentialUpdate> {
        Box::pin(async move {
            let config = ClaudecodeConfig::from_view(context.provider)?;
            let secret = context.credential.secret;
            let refresh_token = match non_empty(secret.get("refresh_token")) {
                Some(token) => token,
                None if non_empty(secret.get("cookie")).is_some() => {
                    return Err(UpstreamError::RefreshRejected(
                        "claude.ai cookie login was removed (client attestation); sign in again with the OAuth login".into(),
                    ));
                }
                None => {
                    return Err(UpstreamError::RefreshRejected(
                        "credential has no refresh token".into(),
                    ));
                }
            };
            let stored = previous_scopes(secret);
            let mut scopes = OAUTH_SCOPE.split(' ').collect::<Vec<_>>();
            for scope in stored.iter().map(String::as_str) {
                if PRESERVED_SCOPES.contains(&scope) && !scopes.contains(&scope) {
                    scopes.push(scope);
                }
            }
            let (mut status, mut bytes) = request_refresh(
                context.client,
                &config.token_url,
                refresh_token,
                &scopes.join(" "),
            )
            .await?;
            // CLI 2.1.302: a credential granted `user:inference` retries an
            // `invalid_scope` rejection with exactly the scopes it holds.
            if status == StatusCode::BAD_REQUEST
                && stored.iter().any(|scope| scope == "user:inference")
                && token_error(&bytes).0.as_deref() == Some("invalid_scope")
            {
                (status, bytes) = request_refresh(
                    context.client,
                    &config.token_url,
                    refresh_token,
                    &stored.join(" "),
                )
                .await?;
            }
            if !status.is_success() {
                return Err(refresh_failure(status, bytes));
            }
            let tokens: TokenResponse =
                serde_json::from_slice(&bytes).map_err(|e| invalid_response(e.to_string()))?;
            let mut credential = credential_from_tokens(
                tokens,
                Some(refresh_token.to_owned()),
                stored,
                previous_fields(secret),
            )?;
            // The CLI caps rotations at the original grant deadline. A legacy
            // login without a known deadline remains unknown until a new login.
            credential.refresh_expires_at_ms = secret
                .get("refresh_expires_at_ms")
                .and_then(Value::as_i64)
                .map(|prior| prior.min(credential.refresh_expires_at_ms.unwrap_or(prior)));
            Ok(CredentialUpdate {
                metadata: Some({
                    let mut metadata = context
                        .credential
                        .metadata
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    metadata.extend(credential.provider_fields.clone());
                    Value::Object(metadata)
                }),
                expires_at_ms: credential.expires_at_ms,
                secret: secret_json(&credential)?,
            })
        })
    }
}
