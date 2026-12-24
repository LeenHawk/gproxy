//! Route layout, credential injection and header filtering for the Anthropic
//! API, plus the body shaping each route needs.

use super::federation::{self, FEDERATION_KIND};
use super::hygiene;
use super::{ANTHROPIC_VERSION, Claudeapi, ClaudeapiConfig, DEFAULT_BASE_URL, ID};
use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, ChannelHeaders, HOST_CONFIG_KEYS,
    HeaderAllowlist, PrepareContext, QuotaHeaders, QuotaQuery, forwardable,
};
use crate::channels::shared::{cache, claude_images, claude_tool_search};
use gproxy_protocol::connection::Bytes;
use gproxy_protocol::{Dialect, HttpBody, Operation, OperationKey, WireFamily, WireRequest};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, CredentialCompletion, CredentialMaterial, CredentialRefresh, LoginMode, ProviderView,
    UpstreamError, UpstreamKind,
};
use http::{HeaderName, HeaderValue, header};

/// Query parameters that carry a client's own credential; never forwarded.
const QUERY_AUTH: &[&str] = &["access_token", "api_key", "key", "x-api-key"];
/// Headers this channel sets itself, so a client cannot supply them.
const CHANNEL_HEADERS: &[&str] = &["anthropic-version"];

/// Headers an Anthropic SDK sends that mean something to the API rather than
/// to the gateway: the feature betas the channel also writes into, and the
/// profile id the Console attaches (v3 `policy::CLAUDE_API`). A provider
/// allow-list narrows what *other* headers a client may add, not these.
pub const CLIENT_HEADERS: ChannelHeaders = ChannelHeaders {
    names: &["anthropic-beta", "anthropic-user-profile-id"],
    prefixes: &[],
};

fn invalid_config(message: impl Into<String>) -> UpstreamError {
    UpstreamError::InvalidConfig(message.into())
}

pub(super) fn base_url(provider: ProviderView<'_>) -> String {
    provider
        .base_url
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .unwrap_or(DEFAULT_BASE_URL)
        .trim_end_matches('/')
        .to_owned()
}

pub(super) fn api_key<'a>(secret: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    secret
        .get(name)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
}

/// Whether the operation is served by the OpenAI SDK compatibility layer.
fn is_chat(dialect: Dialect) -> bool {
    dialect.family() == WireFamily::OpenAi
}

fn unsupported(operation: Operation, dialect: Dialect) -> UpstreamError {
    UpstreamError::UnsupportedOperation(OperationKey { operation, dialect })
}

/// The route for an operation. The API mounts its own paths, so the client's
/// is only consulted for `GetModel`, where the model id lives nowhere else.
fn route(operation: Operation, dialect: Dialect, path: &str) -> Result<String, UpstreamError> {
    if is_chat(dialect) {
        return match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => {
                Ok("/v1/chat/completions".into())
            }
            other => Err(unsupported(other, dialect)),
        };
    }
    Ok(match operation {
        Operation::ListModels => "/v1/models".into(),
        Operation::GetModel => {
            let model = path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|segment| !segment.is_empty())
                .ok_or_else(|| unsupported(operation, dialect))?;
            format!("/v1/models/{model}")
        }
        Operation::CreateFile | Operation::ListFiles => "/v1/files".into(),
        Operation::RetrieveFile | Operation::DeleteFile | Operation::RetrieveFileContent => {
            let path = path.trim_end_matches('/');
            let path = if operation == Operation::RetrieveFileContent {
                path.strip_suffix("/content").unwrap_or(path)
            } else {
                path
            };
            let id = path
                .rsplit('/')
                .next()
                .filter(|segment| !segment.is_empty())
                .ok_or_else(|| unsupported(operation, dialect))?;
            let suffix = if operation == Operation::RetrieveFileContent {
                "/content"
            } else {
                ""
            };
            format!("/v1/files/{id}{suffix}")
        }
        Operation::CountTokens => "/v1/messages/count_tokens".into(),
        Operation::GenerateContent | Operation::StreamGenerateContent => "/v1/messages".into(),
        other => return Err(unsupported(other, dialect)),
    })
}

/// The client's query minus any credential it carried, order preserved.
fn query(source: Option<String>) -> Option<String> {
    let kept = source
        .unwrap_or_default()
        .split('&')
        .filter(|pair| {
            !pair.is_empty() && !QUERY_AUTH.contains(&pair.split('=').next().unwrap_or_default())
        })
        .collect::<Vec<_>>()
        .join("&");
    (!kept.is_empty()).then_some(kept)
}

impl UpstreamKind for Claudeapi {
    fn id(&self) -> &'static str {
        ID
    }

    /// A pasted API key, or a Workload Identity Federation key pair that is
    /// exchanged for short-lived tokens (`federation`).
    fn credential_kinds(&self) -> Vec<&'static str> {
        vec!["api_key", FEDERATION_KIND]
    }

    fn complete_credential(
        &self,
        auth_kind: &str,
        secret: &serde_json::Value,
        current: Option<&serde_json::Value>,
        context: CredentialCompletion<'_>,
    ) -> Result<Option<CredentialMaterial>, UpstreamError> {
        federation::complete(auth_kind, secret, current, context)
    }

    fn validate_credential_secret(&self, secret: &serde_json::Value) -> Result<(), UpstreamError> {
        federation::validate_secret(secret)
    }

    fn initial_credential_expiry(&self, secret: &serde_json::Value) -> Option<i64> {
        federation::initial_expiry(secret)
    }

    fn credential_refresh(&self) -> Option<&dyn CredentialRefresh> {
        Some(self)
    }
}

impl BaseChannel for Claudeapi {
    /// An API key or a federation key pair against Anthropic's own API:
    /// nothing to log into, rate limits on every reply and an organization
    /// cost report to query. `refresh` is the federation token exchange.
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Claude API (Anthropic)",
            credential_kinds: self.credential_kinds(),
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::ApiKey],
            capabilities: ChannelCapabilities {
                refresh: true,
                quota_query: true,
                ..Default::default()
            },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Anthropic API origin; defaults to https://api.anthropic.com. Provider column, not config JSON.",
                ).with_placeholder(super::config::DEFAULT_BASE_URL),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static headers added to every upstream request.",
                ),
                ConfigKey::optional(
                    "enable_claude_magic_cache",
                    ConfigKeyKind::Bool,
                    "Turn a client's magic cache string in a Messages or count_tokens body into cache_control. The strings are stripped either way.",
                ),
                ConfigKey::optional(
                    "auto_tool_search",
                    ConfigKeyKind::Bool,
                    "Opt into BM25 discovery for large Messages tool catalogs on supported Claude models.",
                ),
                ConfigKey::optional(
                    "tool_search_threshold",
                    ConfigKeyKind::Integer,
                    "Minimum number of tools for automatic search (default 30).",
                ),
                ConfigKey::optional(
                    "fallback_mode",
                    ConfigKeyKind::String,
                    "Server-side fallback for Messages requests that name none: off (default), default, or models.",
                ),
                ConfigKey::optional(
                    "fallback_models",
                    ConfigKeyKind::Json,
                    "The chain fallback_mode `models` installs; at most three are sent.",
                ),
                ConfigKey::optional(
                    "quota_base_url",
                    ConfigKeyKind::String,
                    "Origin of the organization cost report when it differs from base_url.",
                ).with_placeholder(super::config::QUOTA_DEFAULT_BASE_URL),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    /// Claude natively, plus Chat Completions on Anthropic's OpenAI SDK
    /// compatibility layer, which serves conversations only.
    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => {
                vec![Dialect::Claude, Dialect::OpenAiChat]
            }
            Operation::ListModels
            | Operation::GetModel
            | Operation::CountTokens
            | Operation::CreateFile
            | Operation::ListFiles
            | Operation::RetrieveFile
            | Operation::DeleteFile
            | Operation::RetrieveFileContent => {
                vec![Dialect::Claude]
            }
            _ => Vec::new(),
        }
    }

    /// A buffered Messages or count_tokens body is shaped; a Chat Completions
    /// body only loses its prefill and gains the streaming usage opt-in. A
    /// streamed request body passes through untouched, as in `claudecode`.
    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        let config = ClaudeapiConfig::from_view(ctx.provider)?;
        // A federation credential sends the token its last exchange stored;
        // an API key goes out as it is.
        let federated = federation::is_federation(&ctx.credential);
        let key = if federated {
            federation::access_token(ctx.credential.secret)?
        } else {
            api_key(ctx.credential.secret, "api_key").ok_or(UpstreamError::InvalidCredential)?
        };
        let operation = ctx.operation.operation;
        let dialect = ctx.operation.dialect;
        let allowlist = HeaderAllowlist::from_view_for(ctx.provider, CLIENT_HEADERS)?;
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
                route(operation, dialect, &path)?
            ),
        };
        let uri = match query(source_query) {
            Some(q) if url.contains('?') => format!("{url}&{q}"),
            Some(q) => format!("{url}?{q}"),
            None => url,
        };

        let mut headers = forwardable(&source, allowlist.as_ref(), CHANNEL_HEADERS);
        let messages = matches!(
            operation,
            Operation::GenerateContent | Operation::StreamGenerateContent
        );
        let body = match body {
            HttpBody::Bytes(bytes) if is_chat(dialect) && messages => {
                let bytes = match hygiene::json_object(&bytes) {
                    Some(mut value) => {
                        hygiene::chat(&mut value);
                        Bytes::from(value.to_string())
                    }
                    None => bytes,
                };
                HttpBody::Bytes(bytes)
            }
            HttpBody::Bytes(bytes) if messages => match hygiene::json_object(&bytes) {
                Some(mut value) => {
                    if config.auto_tool_search {
                        claude_tool_search::apply(&mut value, config.tool_search_threshold);
                    }
                    claude_images::fit(&mut value, false);
                    hygiene::messages(
                        &mut value,
                        &mut headers,
                        config.enable_claude_magic_cache,
                        &config.fallback_mode,
                        &config.fallback_models,
                    );
                    HttpBody::Bytes(Bytes::from(value.to_string()))
                }
                None => HttpBody::Bytes(bytes),
            },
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

        if federated {
            headers.insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| UpstreamError::InvalidCredential)?,
            );
        } else {
            headers.insert(
                HeaderName::from_static("x-api-key"),
                HeaderValue::from_str(key).map_err(|_| UpstreamError::InvalidCredential)?,
            );
        }
        headers.insert(
            HeaderName::from_static("anthropic-version"),
            HeaderValue::from_static(ANTHROPIC_VERSION),
        );
        for (name, value) in &config.headers {
            headers.insert(
                HeaderName::from_bytes(name.as_bytes())
                    .map_err(|_| invalid_config(format!("header `{name}`")))?,
                HeaderValue::from_str(value)
                    .map_err(|_| invalid_config(format!("header `{name}`")))?,
            );
        }
        // A key that is not scoped to one workspace must name it on every
        // request. The workspace belongs to the key, so it outranks the
        // provider-wide header.
        if federated {
            // The exchange already scoped the token to one workspace
            // (`workspace_id` is a field of the exchange, not a header), and
            // the header is documented for API keys only. Neither the
            // provider-wide header nor a client's is sent with the token.
            headers.remove("anthropic-workspace-id");
        } else if let Some(workspace) = api_key(ctx.credential.secret, "workspace_id") {
            headers.insert(
                HeaderName::from_static("anthropic-workspace-id"),
                HeaderValue::from_str(workspace).map_err(|_| UpstreamError::InvalidCredential)?,
            );
        }
        let mut builder = http::Request::builder().method(method).uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        builder
            .body(body)
            .map_err(|error| invalid_config(error.to_string()))
    }

    fn quota_headers(&self) -> Option<&dyn QuotaHeaders> {
        Some(self)
    }
    fn quota_query(&self) -> Option<&dyn QuotaQuery> {
        Some(self)
    }
}
