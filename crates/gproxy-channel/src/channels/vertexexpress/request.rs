//! The `BaseChannel` implementation: the Gemini operations express mode
//! serves, and how one request is built. Every operation is one HTTP
//! exchange; the body is Gemini's own and passes through untouched, except
//! for generation that carries a magic tool delivery string.

use super::{ID, VertexExpress, endpoint, models};
use crate::channel::{
    BaseChannel, ChannelCapabilities, ChannelDescriptor, HOST_CONFIG_KEYS, HeaderAllowlist,
    OperationContext, PrepareContext, forwardable,
};
use crate::channels::shared::tool_delivery;
use gproxy_protocol::{Dialect, HttpBody, Operation, WireResponse};
use gproxy_upstream::{
    ConfigKey, ConfigKeyKind, LoginMode, ProviderView, UpstreamError, UpstreamFuture, UpstreamKind,
};

impl UpstreamKind for VertexExpress {
    fn id(&self) -> &'static str {
        ID
    }

    fn validate_credential_secret(&self, secret: &serde_json::Value) -> Result<(), UpstreamError> {
        if secret
            .get("api_key")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|key| !key.trim().is_empty())
        {
            Ok(())
        } else {
            Err(UpstreamError::InvalidConfig(
                "credential requires a nonempty `api_key`".into(),
            ))
        }
    }
}

impl BaseChannel for VertexExpress {
    fn descriptor(&self) -> ChannelDescriptor {
        ChannelDescriptor {
            id: ID,
            display_name: "Google Vertex AI Express",
            credential_kinds: vec!["api_key"],
            login_variants: self.login_variants(),
            login_modes: vec![LoginMode::ApiKey],
            capabilities: ChannelCapabilities::default(),
            config_keys: [ConfigKey::optional(
                "location",
                ConfigKeyKind::String,
                "Vertex region, for example us-central1 or global. Credential location overrides this default; defaults to global. Only the origin changes, not the publisher-scoped path.",
            ).with_placeholder("global"), ConfigKey::optional(
                "base_url",
                ConfigKeyKind::String,
                "Complete origin, replacing https://aiplatform.googleapis.com. Provider column, not config JSON. Overrides the region-derived origin; Express mode requires no project.",
            ).with_placeholder(endpoint::DEFAULT_ORIGIN), tool_delivery::config_key()]
            .into_iter()
            .chain(HOST_CONFIG_KEYS)
            .collect(),
        }
    }

    fn local_operations(&self) -> &'static [Operation] {
        &[Operation::ListModels, Operation::GetModel]
    }

    /// Express mode serves Google's own models only, through the Gemini wire.
    fn native_dialects(&self, _provider: ProviderView<'_>, operation: Operation) -> Vec<Dialect> {
        match operation {
            Operation::GenerateContent
            | Operation::StreamGenerateContent
            | Operation::CountTokens
            | Operation::ListModels
            | Operation::GetModel => vec![Dialect::Gemini],
            _ => Vec::new(),
        }
    }

    fn prepare(&self, ctx: PrepareContext<'_>) -> Result<http::Request<HttpBody>, UpstreamError> {
        let key = ctx
            .credential
            .secret
            .get("api_key")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or(UpstreamError::InvalidCredential)?;
        let location = [
            ctx.credential.metadata.get("location"),
            ctx.credential.secret.get("location"),
            ctx.provider.config.get("location"),
        ]
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::trim)
        .find(|value| !value.is_empty());
        let origin = endpoint::origin(ctx.provider.base_url, location)?;
        let uri = endpoint::method_url(
            Some(&origin),
            ctx.endpoint_override,
            ctx.operation,
            &ctx.request.path,
            ctx.request.query.as_deref(),
            key,
        )?;
        let allowlist = HeaderAllowlist::from_view_for(
            ctx.provider,
            crate::channel::ChannelHeaders::native(ctx.operation.dialect),
        )?;
        let headers = forwardable(&ctx.request.headers, allowlist.as_ref(), &[]);
        let mut builder = http::Request::builder()
            .method(ctx.request.method.clone())
            .uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        builder
            .body(ctx.request.body)
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))
    }

    fn list_models<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(async move { models::reply(Operation::ListModels, &context.request.path) })
    }

    fn get_model<'a>(
        &'a self,
        context: OperationContext<'a>,
    ) -> UpstreamFuture<'a, WireResponse<HttpBody>> {
        Box::pin(async move { models::reply(Operation::GetModel, &context.request.path) })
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
