//! URL layout, credential injection and header filtering for AI Studio.

use super::{Aistudio, AistudioConfig, DEFAULT_BASE_URL, ID, OPENAI_PREFIX};
use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, ChannelHeaders, HOST_CONFIG_KEYS,
    HeaderAllowlist, OperationContext, PrepareContext, UsageExtras, forwardable,
};
use crate::channels::shared::tool_delivery;
use gproxy_protocol::{Dialect, HttpBody, Operation, WireFamily, WireRequest, WireResponse};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, LoginMode, ProviderView, UpstreamError, UpstreamFuture, UpstreamKind,
};
use http::{HeaderName, HeaderValue, header};

/// The API key header of the native Gemini surface.
const GOOG_API_KEY: &str = "x-goog-api-key";
const LIVE_PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// Query parameters that carry a client's own credential; never forwarded.
const QUERY_AUTH: &[&str] = &["access_token", "api_key", "key", "x-api-key"];
/// Headers this channel sets itself, so a client cannot supply them.
const CHANNEL_HEADERS: &[&str] = &[GOOG_API_KEY];

/// Headers a Google client sends that carry meaning to the upstream rather
/// than to the gateway: the resumable-upload protocol of the Files API and
/// ranged downloads (v3 `policy::AISTUDIO`). A provider allow-list narrows
/// what *other* headers a client may add; it must not strip these.
pub const CLIENT_HEADERS: ChannelHeaders = ChannelHeaders {
    names: &["range"],
    prefixes: &["x-goog-upload-"],
};

/// Whether the operation's native dialect is served by the OpenAI
/// compatibility layer rather than by the Gemini methods.
fn is_openai(dialect: Dialect) -> bool {
    dialect.family() == WireFamily::OpenAi
}

/// The upstream path. Client paths already shaped for the native Gemini
/// methods are forwarded as they are; paths shaped for OpenAI's own layout
/// (`/v1/...`) move onto the compatibility prefix, where AI Studio actually
/// serves them. Video jobs are OpenAI-shaped even on the Gemini dialect,
/// because that is the only place AI Studio exposes them (v3 `prepare.rs`).
fn upstream_path(dialect: Dialect, operation: Operation, path: &str) -> String {
    if operation == Operation::ConnectRealtime && dialect == Dialect::Gemini {
        return LIVE_PATH.to_owned();
    }
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    if is_openai(dialect) {
        return match path.strip_prefix("/v1/") {
            Some(rest) => format!("{OPENAI_PREFIX}/{rest}"),
            None => path,
        };
    }
    if matches!(
        operation,
        Operation::CreateVideo
            | Operation::RetrieveVideo
            | Operation::ListVideos
            | Operation::DeleteVideo
            | Operation::DownloadVideoContent
    ) && let Some(suffix) = path.strip_prefix("/v1/videos")
    {
        return format!("{OPENAI_PREFIX}/videos{suffix}");
    }
    path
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

impl Aistudio {
    fn build<B>(
        &self,
        ctx: PrepareContext<'_, B>,
    ) -> Result<(http::request::Builder, WireRequest<B>), UpstreamError> {
        let config = AistudioConfig::from_view(ctx.provider)?;
        let key = ctx
            .credential
            .secret
            .get("api_key")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or(UpstreamError::InvalidCredential)?;
        let dialect = ctx.operation.dialect;
        let mut request = ctx.request;
        let url = match ctx.endpoint_override {
            Some(url) => url.to_owned(),
            None => {
                let base = ctx
                    .provider
                    .base_url
                    .map(str::trim)
                    .filter(|base| !base.is_empty())
                    .unwrap_or(DEFAULT_BASE_URL)
                    .trim_end_matches('/');
                format!(
                    "{base}{}",
                    upstream_path(dialect, ctx.operation.operation, &request.path)
                )
            }
        };
        let url = if ctx.operation.operation == Operation::ConnectRealtime {
            url.replacen("https://", "wss://", 1)
                .replacen("http://", "ws://", 1)
        } else {
            url
        };
        let uri = match query(request.query.take()) {
            Some(q) if url.contains('?') => format!("{url}&{q}"),
            Some(q) => format!("{url}?{q}"),
            None => url,
        };
        let allowlist = HeaderAllowlist::from_view_for(ctx.provider, CLIENT_HEADERS)?;
        let mut headers = forwardable(&request.headers, allowlist.as_ref(), CHANNEL_HEADERS);
        if is_openai(dialect) {
            headers.insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| UpstreamError::InvalidCredential)?,
            );
        } else {
            headers.insert(
                HeaderName::from_static(GOOG_API_KEY),
                HeaderValue::from_str(key).map_err(|_| UpstreamError::InvalidCredential)?,
            );
        }
        for (name, value) in &config.headers {
            headers.insert(
                HeaderName::from_bytes(name.as_bytes())
                    .map_err(|_| UpstreamError::InvalidConfig(format!("header `{name}`")))?,
                HeaderValue::from_str(value)
                    .map_err(|_| UpstreamError::InvalidConfig(format!("header `{name}`")))?,
            );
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

impl UpstreamKind for Aistudio {
    fn id(&self) -> &'static str {
        ID
    }
}

impl BaseChannel for Aistudio {
    /// An API key against one origin serving two surfaces; nothing to log
    /// into, nothing to refresh, no account endpoint to read a balance from.
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Google AI Studio",
            credential_kinds: vec!["api_key"],
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::ApiKey],
            capabilities: ChannelCapabilities { websocket: true, ..ChannelCapabilities::default() },
            config_keys: [
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Gemini API origin; defaults to https://generativelanguage.googleapis.com. Provider column, not config JSON.",
                ).with_placeholder(super::config::DEFAULT_BASE_URL),
                ConfigKey::optional(
                    "headers",
                    ConfigKeyKind::HeaderList,
                    "Static headers added to every upstream request.",
                ),
                crate::channels::shared::tool_delivery::config_key(),
            ]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    /// Gemini natively, plus what the OpenAI compatibility layer covers:
    /// Chat Completions, the models list and embeddings. The layer speaks no
    /// Responses, so `Dialect::OpenAi` is only claimed where AI Studio's
    /// OpenAI-shaped routes are the whole surface (models, videos).
    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => {
                vec![
                    Dialect::Gemini,
                    Dialect::OpenAiChat,
                    Dialect::GeminiInteractions,
                ]
            }
            Operation::ListModels | Operation::GetModel => vec![Dialect::Gemini, Dialect::OpenAi],
            Operation::CreateEmbedding => vec![Dialect::Gemini, Dialect::OpenAi],
            Operation::RetrieveInteraction
            | Operation::CancelInteraction
            | Operation::DeleteInteraction => vec![Dialect::GeminiInteractions],
            Operation::CountTokens
            | Operation::CreateDecision
            | Operation::ConnectRealtime
            | Operation::BatchCreateEmbedding
            | Operation::CreateImage
            | Operation::CreateFile
            | Operation::ListFiles
            | Operation::RetrieveFile
            | Operation::RetrieveFileContent
            | Operation::DeleteFile => vec![Dialect::Gemini],
            Operation::CreateVideo | Operation::RetrieveVideo => {
                vec![Dialect::Gemini, Dialect::OpenAi]
            }
            _ => Vec::new(),
        }
    }

    /// Every body is forwarded as it came, generation with a magic tool
    /// delivery string aside. Core has already asked a Chat Completions
    /// stream for its closing usage chunk.
    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        let (builder, request) = self.build(ctx)?;
        builder
            .body(request.body)
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))
    }

    fn generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(tool_delivery::http(
            self,
            Operation::GenerateContent,
            context,
        ))
    }

    fn stream_generate_content<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(tool_delivery::http(
            self,
            Operation::StreamGenerateContent,
            context,
        ))
    }

    fn usage_extras(&self) -> Option<&dyn UsageExtras> {
        Some(self)
    }

    fn prepare_connect(
        &self,
        ctx: PrepareContext<'_, ()>,
    ) -> Result<http::Request<()>, UpstreamError> {
        if ctx.operation.operation != Operation::ConnectRealtime
            || ctx.operation.dialect != Dialect::Gemini
        {
            return Err(UpstreamError::UnsupportedOperation(ctx.operation));
        }
        let (builder, _) = self.build(ctx)?;
        builder
            .body(())
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))
    }
}
