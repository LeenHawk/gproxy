//! The `BaseChannel` implementation: which dialects Vertex serves natively,
//! and how one request is built. Model listing aggregates publisher pages;
//! the remaining operations use the default HTTP flow.

use super::config::VertexConfig;
use super::endpoint;
use super::{ID, Vertex, auth};
use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, HOST_CONFIG_KEYS, HeaderAllowlist,
    OperationContext, PrepareContext, forwardable,
};
use crate::channels::shared::{claude_images, google_model, tool_delivery};
use gproxy_protocol::{
    Dialect, HttpBody, Operation, OperationKey, WireRequest, WireResponse, connection::Bytes,
};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, CredentialRefresh, ProviderView, UpstreamError, UpstreamFuture,
    UpstreamKind,
};
use http::{HeaderValue, header};
use serde_json::Value;

/// The `anthropic_version` Vertex's Anthropic publisher requires; it replaces
/// the `anthropic-version` header the direct API uses.
const VERTEX_ANTHROPIC_VERSION: &str = gproxy_protocol::claude::API_VERSION;

impl UpstreamKind for Vertex {
    fn id(&self) -> &'static str {
        ID
    }

    fn validate_credential_secret(&self, secret: &serde_json::Value) -> Result<(), UpstreamError> {
        auth::validate_secret(secret)
    }

    fn initial_credential_expiry(&self, secret: &serde_json::Value) -> Option<i64> {
        if auth::access_token(secret).is_err() {
            Some(0)
        } else {
            secret
                .get("expires_at_ms")
                .and_then(serde_json::Value::as_i64)
        }
    }

    fn credential_refresh(&self) -> Option<&dyn CredentialRefresh> {
        Some(self)
    }
}

impl BaseChannel for Vertex {
    fn claude_fallback(&self) -> Option<crate::channel::ClaudeFallback> {
        Some(crate::channel::ClaudeFallback {
            credit: true,
            recommended_model: "claude-opus-4-8",
        })
    }

    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Google Vertex AI",
            credential_kinds: vec!["service_account"],
            login_variants: self.login_variants(),
            login_modes: Vec::new(),
            capabilities: ChannelCapabilities {
                refresh: true,
                ..ChannelCapabilities::default()
            },
            config_keys: [
                ConfigKey::optional(
                    "project",
                    ConfigKeyKind::String,
                    "Google Cloud project id. Required unless the service-account key carries its own project_id.",
                ),
                ConfigKey::optional(
                    "location",
                    ConfigKeyKind::String,
                    "Vertex region, for example us-central1, europe-west4 or global. Decides both the origin host and the method path; credential location overrides this default; defaults to us-central1.",
                ).with_placeholder(super::config::DEFAULT_LOCATION),
                ConfigKey::optional(
                    "base_url",
                    ConfigKeyKind::String,
                    "Complete origin, replacing the regional https://{location}-aiplatform.googleapis.com. Provider column, not config JSON.",
                ).with_placeholder("https://{location}-aiplatform.googleapis.com"),
                crate::channels::shared::tool_delivery::config_key(),
            ]
            .into_iter()
            .chain(crate::channel::CLAUDE_FALLBACK_KEYS)
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    fn list_models<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, gproxy_protocol::WireResponse<HttpBody>> {
        Box::pin(super::models::list(self, context))
    }

    fn get_model<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, gproxy_protocol::WireResponse<HttpBody>> {
        Box::pin(super::models::get(self, context))
    }

    /// Vertex resells each publisher's own wire. Google's models speak Gemini,
    /// Anthropic's speak Claude Messages through `rawPredict`, and the
    /// OpenAI-compatible Chat surface is offered alongside both. Which
    /// publisher a provider actually has access to is routing configuration,
    /// not something this channel can know.
    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => {
                vec![Dialect::Gemini, Dialect::Claude, Dialect::OpenAiChat]
            }
            Operation::CountTokens => vec![Dialect::Gemini, Dialect::Claude],
            Operation::ListModels
            | Operation::GetModel
            | Operation::CreateEmbedding
            | Operation::BatchCreateEmbedding => vec![Dialect::Gemini],
            _ => Vec::new(),
        }
    }

    fn native_dialects_for_model(
        &self,
        provider: ProviderView<'_>,
        operation: Operation,
        model: Option<&str>,
    ) -> Vec<Dialect> {
        // Only an explicit publisher selects a model-specific wire. A bare
        // or unknown name is not evidence for guessing its publisher.
        let Some(publisher) = model.and_then(google_model::publisher) else {
            return self.native_dialects(provider, operation);
        };
        match operation {
            Operation::GenerateContent | Operation::StreamGenerateContent => match publisher {
                "anthropic" => vec![Dialect::Claude],
                "google" => vec![Dialect::Gemini, Dialect::OpenAiChat],
                _ => self.native_dialects(provider, operation),
            },
            Operation::CountTokens => match publisher {
                "anthropic" => vec![Dialect::Claude],
                "google" => vec![Dialect::Gemini],
                _ => self.native_dialects(provider, operation),
            },
            Operation::CreateEmbedding | Operation::BatchCreateEmbedding
                if publisher == "anthropic" =>
            {
                Vec::new()
            }
            _ => self.native_dialects(provider, operation),
        }
    }

    /// The URL names the model for most of this upstream's methods, so a
    /// request whose model lives in the body has to be read to be addressed.
    /// A streamed request body cannot be read here, and the error says so
    /// rather than sending an unaddressed request.
    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        let config = VertexConfig::from_view(ctx.provider)?;
        let place = endpoint::resolve(&config, ctx.provider, ctx.credential)?;
        let token = auth::access_token(ctx.credential.secret)?;
        let model = model_for(&ctx.request, ctx.operation)?;
        let uri = endpoint::method_url(
            &place,
            ctx.endpoint_override,
            ctx.operation,
            ctx.request.query.as_deref(),
            model.as_deref(),
        )?;
        let allowlist = HeaderAllowlist::from_view_for(
            ctx.provider,
            crate::channel::ChannelHeaders::native(ctx.operation.dialect),
        )?;
        let mut headers = forwardable(&ctx.request.headers, allowlist.as_ref(), &[]);
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| UpstreamError::InvalidCredential)?,
        );
        // Vertex's Anthropic publisher rejects the direct API's version header.
        if ctx.operation.dialect == Dialect::Claude {
            headers.remove("anthropic-version");
        }
        let body = body(ctx.request.body, ctx.operation)?;
        let mut builder = http::Request::builder()
            .method(ctx.request.method.clone())
            .uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        builder
            .body(body)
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
}

/// Where the upstream model comes from for each addressed method: Gemini puts
/// it in the path, Anthropic in the body, and the OpenAI-compatible surface's
/// URL names no model at all.
fn model_for(
    request: &WireRequest<HttpBody>,
    operation: OperationKey,
) -> Result<Option<String>, UpstreamError> {
    match (operation.operation, operation.dialect) {
        (Operation::ListModels, _) | (_, Dialect::OpenAiChat) => Ok(None),
        // Anthropic's token counter is addressed by a fixed model name.
        (Operation::CountTokens, Dialect::Claude) => Ok(None),
        (_, Dialect::Claude) => {
            let body = buffered(&request.body, operation)?;
            let value: Value = serde_json::from_slice(body)
                .map_err(|error| UpstreamError::InvalidRequest(error.to_string()))?;
            let model = value
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .ok_or_else(|| {
                    UpstreamError::InvalidRequest(
                        "a Claude request to Vertex must name its model in the body".into(),
                    )
                })?;
            Ok(Some(model.to_owned()))
        }
        _ => google_model::from_path(&request.path),
    }
}

/// OpenAPI Chat's model is passed through unchanged, for buffered and streamed
/// bodies alike. Anthropic generation names its model in the URL instead, and
/// token counting keeps the publisher-local id in the body.
fn body(body: HttpBody, operation: OperationKey) -> Result<HttpBody, UpstreamError> {
    if operation.dialect != Dialect::Claude {
        return Ok(body);
    }
    let bytes = buffered(&body, operation)?;
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|error| UpstreamError::InvalidRequest(error.to_string()))?;
    claude_images::fit(&mut value, true);
    let object = value.as_object_mut().ok_or_else(|| {
        UpstreamError::InvalidRequest("a Claude request body must be a JSON object".into())
    })?;
    object.insert(
        "anthropic_version".into(),
        Value::String(VERTEX_ANTHROPIC_VERSION.into()),
    );
    if operation.operation != Operation::CountTokens {
        object.remove("model");
    } else if let Some(model) = object.get("model").and_then(Value::as_str) {
        let id = google_model::anthropic_id(model)?;
        object.insert("model".into(), Value::String(id));
    }
    let encoded = serde_json::to_vec(&value)
        .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))?;
    Ok(HttpBody::Bytes(Bytes::from(encoded)))
}

fn buffered(body: &HttpBody, operation: OperationKey) -> Result<&[u8], UpstreamError> {
    match body {
        HttpBody::Bytes(bytes) => Ok(bytes),
        HttpBody::Stream(_) => Err(UpstreamError::InvalidConfig(format!(
            "{:?} on Vertex needs a buffered request body: the model and the \
             anthropic_version are read from it",
            operation.operation
        ))),
    }
}
