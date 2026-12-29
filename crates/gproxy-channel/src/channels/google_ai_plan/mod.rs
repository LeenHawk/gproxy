//! Google AI plan: a Google AI Ultra subscription used through the Gemini
//! API's per-user quota endpoint, the route Google opened to third-party
//! coding tools in November 2026.
//!
//! Wire facts follow the merged client implementations, there being no
//! public reference yet: OpenCode
//! `packages/core/src/plugin/provider/google-ai-plan.ts` and
//! `packages/core/src/oauth/dpop.ts` (anomalyco/opencode#67447), OpenClaw
//! `extensions/google/plan-oauth.ts` and
//! `packages/ai/src/providers/google-interactions*.ts` (openclaw#208947), and
//! the models.dev `providers/google-ai-plan` notes (models.dev#15162,
//! confirmed live 2026-12-01).
//!
//! - Sign-in is an installed-app authorization code flow with PKCE and an
//!   OpenID `nonce`, asking for `openid email profile` plus the dedicated
//!   `generative-language.peruserquota` scope. Google binds the refresh token
//!   to a P-256 device key (DPoP, RFC 9449): every call to the token endpoint
//!   carries an ES256 proof signed with that key. See `oauth`.
//! - Generation is `POST /v1beta/interactions:createPerUserQuota` with the
//!   Gemini Interactions body and the access token as a plain bearer; an API
//!   key is refused, and no DPoP proof goes with inference.
//! - Google attributes plan traffic per application by the OAuth client and
//!   a plain `<harness>/<semver>` user agent. Google approves each client for
//!   one tool and forbids sharing it, so the sign-in presents an approved
//!   tool's client as a login variant — OpenCode (the default) or OpenClaw —
//!   and a provider with a client Google approved for it sets `client_id`,
//!   `client_secret` and `user_agent` to override whichever is chosen.
//! - Only the plan's release models are served; other ids answer 400 "not
//!   supported for per-user quota". The model list is answered locally.
//!
//! The credential is an `OAuthCredential`; the device key, the last DPoP
//! nonce and the client the login used travel in `provider_secrets`, the
//! account email and subject in `provider_fields`.

mod oauth;

use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, HOST_CONFIG_KEYS, HeaderAllowlist,
    OperationContext, PrepareContext, Rejection, RejectionContext, RejectionKind, error_object,
    forwardable, go_duration, insert_configured, retry_after, standard_rejection,
    strip_query_auth,
};
use gproxy_protocol::{
    Dialect, HttpBody, Operation, WireResponse, connection::Bytes,
};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, CredentialRefresh, LoginMode, LoginVariant, OAuthAuthorizationCode,
    ProviderView,
    UpstreamError, UpstreamFuture, UpstreamKind,
};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const ID: &str = "google_ai_plan";
pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";
/// The per-user quota method of the Interactions API.
pub const GENERATE_PATH: &str = "/v1beta/interactions:createPerUserQuota";
pub const DEFAULT_AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const DEFAULT_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Any loopback port works for a Desktop client; the login listens on one
/// under this path.
pub const DEFAULT_REDIRECT_URI: &str = "http://127.0.0.1:1458/oauth2callback";
pub const QUOTA_SCOPE: &str = "https://www.googleapis.com/auth/generative-language.peruserquota";

/// One approved tool whose OAuth client Google attributes plan traffic to.
/// Google approves each client for one tool and forbids sharing it, so
/// presenting a tool's client with its user agent is impersonating that tool.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    /// The `LoginVariant::id` this preset answers to.
    pub id: &'static str,
    pub label: &'static str,
    /// The tool's allowlisted Desktop app client. Its secret is not
    /// confidential (RFC 8252 §8.5) but `/token` wants it.
    pub client_id: &'static str,
    pub client_secret: &'static str,
    /// The plain `<harness>/<semver>` user agent the tool is attributed by.
    pub user_agent: &'static str,
}

/// OpenCode's client and user agent (`google-ai-plan.ts`), at its latest
/// release (v1.19.6, 2026-11-17).
pub const OPENCODE: Preset = Preset {
    id: "opencode",
    label: "OpenCode",
    client_id: "680186431664-n77kagmc2shlutibutg718vdv027dpl1.apps.googleusercontent.com",
    client_secret: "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",
    user_agent: "opencode/1.19.6",
};

/// OpenClaw's client and user agent (`extensions/google/plan-oauth.ts`,
/// `resolveGoogleApiClientHeaders`), at its latest release (v2026.12.1).
pub const OPENCLAW: Preset = Preset {
    id: "openclaw",
    label: "OpenClaw",
    client_id: "627614795142-8cahe9iqbo1i08bqtjap2dap8gtd1p2f.apps.googleusercontent.com",
    client_secret: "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",
    user_agent: "openclaw/2026.12.1",
};

/// The presets, in the order the login lists them; the first is the default
/// when a sign-in names no variant.
pub const PRESETS: &[Preset] = &[OPENCODE, OPENCLAW];

fn preset(variant: Option<&str>) -> Preset {
    variant
        .map(str::trim)
        .and_then(|id| PRESETS.iter().find(|preset| preset.id == id).copied())
        .unwrap_or(OPENCODE)
}

/// The plan's release models with Google's names, its default first
/// (`google-ai-plan.ts` `models`, models.dev `providers/google-ai-plan`).
pub const MODELS: &[(&str, &str)] = &[
    ("gemini-helium", "Gemini Helium"),
    ("gemini-4-hydrogen", "Gemini 4 Hydrogen"),
    ("gemini-4-neon", "Gemini 4 Neon"),
    ("gemini-4-carbon", "Gemini 4 Carbon"),
    ("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite"),
    ("gemini-flash-lite-latest", "Gemini Flash-Lite Latest"),
];

/// Headers the channel owns: the bearer, the attributed user agent, and the
/// Google identity headers an API-key client may carry.
const CHANNEL_HEADERS: &[&str] = &[
    "user-agent",
    "x-goog-api-client",
    "x-goog-user-project",
    "dpop",
    "cookie",
];

/// Provider `config` JSON understood by this channel. Unknown keys ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct GoogleAiPlanConfig {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub user_agent: String,
    /// Static headers added to every generation request.
    pub headers: BTreeMap<String, String>,
}

impl GoogleAiPlanConfig {
    pub fn from_view(provider: ProviderView<'_>) -> Result<Self, UpstreamError> {
        serde_json::from_value(provider.config.clone())
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))
    }

    fn authorize_url(&self) -> &str {
        or(&self.authorize_url, DEFAULT_AUTHORIZE_URL)
    }

    fn token_url(&self) -> &str {
        or(&self.token_url, DEFAULT_TOKEN_URL)
    }

    /// The client and user agent a *new* sign-in presents: the operator's own
    /// client from config if set, else the chosen preset. A configured client
    /// with no user agent is attributed to gproxy, not to a tool it is not.
    fn login_client(&self, variant: Option<&str>) -> (String, String, String) {
        let agent = self.user_agent.trim();
        match self.client_id.trim() {
            "" => {
                let preset = preset(variant);
                (
                    preset.client_id.to_owned(),
                    preset.client_secret.to_owned(),
                    or(agent, preset.user_agent).to_owned(),
                )
            }
            id => (
                id.to_owned(),
                self.client_secret.trim().to_owned(),
                or(agent, concat!("gproxy/", env!("CARGO_PKG_VERSION"))).to_owned(),
            ),
        }
    }

    /// The user agent a stored credential presents on a request or a refresh:
    /// the operator's override wins, else the agent the login recorded, else
    /// OpenCode's.
    fn request_user_agent<'a>(&'a self, stored: Option<&'a str>) -> &'a str {
        match self.user_agent.trim() {
            "" => stored
                .map(str::trim)
                .filter(|agent| !agent.is_empty())
                .unwrap_or(OPENCODE.user_agent),
            agent => agent,
        }
    }
}

fn or<'a>(value: &'a str, default: &'a str) -> &'a str {
    match value.trim() {
        "" => default,
        value => value,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct GoogleAiPlan;

fn base_url(provider: ProviderView<'_>) -> &str {
    provider
        .base_url
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .unwrap_or(DEFAULT_BASE_URL)
        .trim_end_matches('/')
}

fn local_json(status: StatusCode, value: &Value) -> Result<WireResponse<HttpBody>, UpstreamError> {
    let body = serde_json::to_vec(value)
        .map_err(|error| UpstreamError::InvalidResponse(error.to_string()))?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Ok(WireResponse {
        status,
        headers,
        body: HttpBody::Bytes(Bytes::from(body)),
    })
}

fn model_entry(id: &str, name: &str) -> Value {
    json!({
        "name": format!("models/{id}"),
        "baseModelId": id,
        "displayName": name,
        "supportedGenerationMethods": ["generateContent", "streamGenerateContent"],
    })
}

/// The models a `GET /v1beta/models` or `/v1beta/models/{id}` asks about,
/// answered from the plan's fixed list.
fn models_response(
    operation: Operation,
    path: &str,
) -> Result<WireResponse<HttpBody>, UpstreamError> {
    if operation == Operation::ListModels {
        let models = MODELS
            .iter()
            .map(|(id, name)| model_entry(id, name))
            .collect::<Vec<_>>();
        return local_json(StatusCode::OK, &json!({ "models": models }));
    }
    let wanted = path
        .rsplit_once("models/")
        .map(|(_, id)| id.split([':', '?']).next().unwrap_or(id))
        .unwrap_or_default();
    match MODELS.iter().find(|(id, _)| *id == wanted) {
        Some((id, name)) => local_json(StatusCode::OK, &model_entry(id, name)),
        None => local_json(
            StatusCode::NOT_FOUND,
            &json!({"error": {
                "code": 404,
                "status": "NOT_FOUND",
                "message": format!("Model `{wanted}` is not served on the Google AI plan"),
            }}),
        ),
    }
}

impl GoogleAiPlan {
    fn build(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        let operation = ctx.operation;
        if !matches!(
            operation.operation,
            Operation::GenerateContent | Operation::StreamGenerateContent
        ) || operation.dialect != Dialect::GeminiInteractions
        {
            return Err(UpstreamError::UnsupportedOperation(operation));
        }
        let config = GoogleAiPlanConfig::from_view(ctx.provider)?;
        let token = ctx
            .credential
            .secret
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or(UpstreamError::InvalidCredential)?;
        let request = ctx.request;
        // The login recorded the user agent matching the client it signed in
        // under, so traffic stays attributed to that one tool.
        let stored_agent = ctx
            .credential
            .secret
            .pointer("/provider_secrets/user_agent")
            .and_then(Value::as_str);
        let url = match ctx.endpoint_override {
            Some(url) => url.to_owned(),
            None => format!("{}{GENERATE_PATH}", base_url(ctx.provider)),
        };
        // The client addressed `/interactions`; the plan has one method, so
        // only the query (minus any credential) carries over.
        let uri = match request.query.as_deref().map(strip_query_auth) {
            Some(query) if !query.is_empty() => {
                let joiner = if url.contains('?') { '&' } else { '?' };
                format!("{url}{joiner}{query}")
            }
            _ => url,
        };
        let allowlist = HeaderAllowlist::from_view(ctx.provider)?;
        let mut headers = forwardable(&request.headers, allowlist.as_ref(), CHANNEL_HEADERS);
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| UpstreamError::InvalidCredential)?,
        );
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_str(config.request_user_agent(stored_agent))
                .map_err(|_| UpstreamError::InvalidConfig("user_agent".into()))?,
        );
        for (name, value) in &config.headers {
            insert_configured(&mut headers, name, value)?;
        }
        let mut builder = http::Request::builder().method(http::Method::POST).uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        builder
            .body(request.body)
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))
    }
}

impl UpstreamKind for GoogleAiPlan {
    fn id(&self) -> &'static str {
        ID
    }

    fn credential_connection(
        &self,
        provider: ProviderView<'_>,
        credential: gproxy_upstream::CredentialView<'_>,
    ) -> Option<gproxy_client::ConnectionConfig> {
        let config = GoogleAiPlanConfig::from_view(provider).ok()?;
        let stored = credential
            .secret
            .pointer("/provider_secrets/user_agent")
            .and_then(Value::as_str);
        let agent = config
            .headers
            .iter()
            .rev()
            .find(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
            .map(|(_, value)| value.as_str())
            .unwrap_or_else(|| config.request_user_agent(stored));
        match agent.split_once('/')?.0 {
            "opencode" => Some(gproxy_client::cli::droid_opencode()),
            "openclaw" => Some(gproxy_client::cli::command_openclaw()),
            _ => None,
        }
    }

    /// One choice per approved tool whose client the sign-in presents. A
    /// provider that configures a `client_id` of its own overrides whichever
    /// is chosen.
    fn login_variants(&self) -> Vec<LoginVariant> {
        PRESETS
            .iter()
            .map(|preset| LoginVariant {
                id: preset.id,
                label: preset.label,
                mode: LoginMode::AuthorizationCode,
            })
            .collect()
    }

    fn credential_refresh(&self) -> Option<&dyn CredentialRefresh> {
        Some(self)
    }

    /// A pasted secret must carry what refresh needs: the refresh token and
    /// the device key Google bound it to. Without the key the token can never
    /// be renewed, so the credential is refused now rather than at expiry.
    fn validate_credential_secret(&self, secret: &Value) -> Result<(), UpstreamError> {
        let present = |pointer: &str| {
            secret
                .pointer(pointer)
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
        };
        if present("/refresh_token") && present("/provider_secrets/dpop_key") {
            Ok(())
        } else {
            Err(UpstreamError::InvalidCredential)
        }
    }

    fn oauth_authorization_code(&self) -> Option<&dyn OAuthAuthorizationCode> {
        Some(self)
    }
}

impl BaseChannel for GoogleAiPlan {
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Google AI plan (AI Ultra)",
            credential_kinds: vec!["oauth"],
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::AuthorizationCode],
            capabilities: ChannelCapabilities {
                refresh: true,
                ..Default::default()
            },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Gemini API origin; defaults to https://generativelanguage.googleapis.com. Provider column, not config JSON.",
                )
                .with_placeholder(DEFAULT_BASE_URL),
                ConfigKey::optional(
                    "client_id",
                    ConfigKeyKind::String,
                    "Your own OAuth client, if Google approved one for you; overrides the preset chosen at sign-in.",
                )
                .with_placeholder(OPENCODE.client_id),
                ConfigKey::optional(
                    "client_secret",
                    ConfigKeyKind::String,
                    "Secret of the configured client_id.",
                ),
                ConfigKey::optional(
                    "user_agent",
                    ConfigKeyKind::String,
                    "`<harness>/<semver>` user agent Google attributes plan traffic by; overrides the preset's, else gproxy's with your own client.",
                )
                .with_placeholder(OPENCODE.user_agent),
                ConfigKey::optional(
                    "authorize_url",
                    ConfigKeyKind::String,
                    "Google OAuth authorization endpoint for the browser step.",
                )
                .with_placeholder(DEFAULT_AUTHORIZE_URL),
                ConfigKey::optional(
                    "token_url",
                    ConfigKeyKind::String,
                    "Google OAuth token endpoint used by the code exchange and by refresh.",
                )
                .with_placeholder(DEFAULT_TOKEN_URL),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static headers added to every generation request.",
                ),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    fn local_operations(&self) -> &'static [Operation] {
        &[Operation::ListModels, Operation::GetModel]
    }

    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => {
                vec![Dialect::GeminiInteractions]
            }
            Operation::ListModels | Operation::GetModel => vec![Dialect::Gemini],
            _ => Vec::new(),
        }
    }

    /// The body is forwarded as it came: the conversion into Interactions
    /// already asks for `store: false`, and a native client's choice is its
    /// own.
    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        self.build(ctx)
    }

    fn list_models<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(async move { models_response(Operation::ListModels, &context.request.path) })
    }

    fn get_model<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(async move { models_response(Operation::GetModel, &context.request.path) })
    }

    /// The plan's refusals are written in prose (OpenCode `unsupported` and
    /// `describe`): a 400 naming per-user quota is a model the plan does not
    /// include; a daily-limit 429 is the model's allowance for the day, unless
    /// its limit is zero, which again means the plan lacks the model. Other
    /// 429s are per-minute limits.
    fn classify_rejection(&self, context: RejectionContext<'_>) -> Option<Rejection> {
        let value = serde_json::from_slice::<Value>(context.body).ok();
        let message = value
            .as_ref()
            .and_then(error_object)
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let unserved = Rejection {
            kind: RejectionKind::ModelUnserved,
            retry_after: None,
            model_scoped: true,
        };
        if context.status == StatusCode::BAD_REQUEST
            && message.contains("not supported for per-user quota")
        {
            return Some(unserved);
        }
        if context.status == StatusCode::TOO_MANY_REQUESTS
            && ["per day", "daily limit", "today's"]
                .iter()
                .any(|needle| message.contains(needle))
        {
            if message.contains("limit: 0") {
                return Some(unserved);
            }
            let wait = retry_after(context.headers, context.now_ms).or_else(|| {
                message
                    .split_once("retry in ")
                    .and_then(|(_, rest)| go_duration(rest.split_whitespace().next()?.trim_end_matches(['.', ','])))
            });
            return Some(Rejection {
                kind: RejectionKind::QuotaExhausted,
                retry_after: wait,
                model_scoped: true,
            });
        }
        standard_rejection(context)
    }
}

