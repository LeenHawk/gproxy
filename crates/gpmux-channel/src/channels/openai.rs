//! OpenAI and anything that copies it at another base URL.

use crate::{CallContext, Channel, ChannelError, ConfigKey, Descriptor};
use gpmux_protocol::{Body, Dialect, Operation, WireRequest};
use http::{HeaderMap, HeaderValue, header};
use serde_json::Value;

pub struct OpenAi;

static DESCRIPTOR: Descriptor = Descriptor {
    id: "openai",
    name: "OpenAI",
    base_url: "https://api.openai.com",
    config: &[ConfigKey {
        name: "headers",
        help: "Static headers added to every upstream request.",
        required: false,
    }],
    emulation: None,
};

impl Channel for OpenAi {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    fn dialects(&self, operation: Operation, _: Option<&str>) -> &'static [Dialect] {
        match operation {
            Operation::Generate | Operation::StreamGenerate => {
                &[Dialect::OpenAiResponses, Dialect::OpenAiChat]
            }
            Operation::CountTokens => &[Dialect::OpenAiResponses],
            Operation::ListModels => &[Dialect::OpenAiChat, Dialect::OpenAiResponses],
        }
    }

    fn prepare(
        &self,
        context: &CallContext<'_>,
        request: WireRequest,
    ) -> Result<http::Request<Body>, ChannelError> {
        let key = context
            .account
            .secret
            .get("api_key")
            .and_then(Value::as_str)
            .ok_or_else(|| ChannelError::Credential("api_key is missing".into()))?;
        let mut headers = HeaderMap::new();
        for name in [header::CONTENT_TYPE, header::ACCEPT] {
            if let Some(value) = request.headers.get(&name) {
                headers.insert(name, value.clone());
            }
        }
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| ChannelError::Credential("api_key is not a header value".into()))?,
        );
        // Step 3: `config.headers` and the client's `openai-beta`.
        build(context, request, headers)
    }
}

/// `base_url` + path + query, with the headers the channel decided on.
pub(super) fn build(
    context: &CallContext<'_>,
    request: WireRequest,
    headers: HeaderMap,
) -> Result<http::Request<Body>, ChannelError> {
    let base = context
        .account
        .base_url
        .unwrap_or(DESCRIPTOR.base_url)
        .trim_end_matches('/');
    let mut uri = format!("{base}{}", request.path);
    if let Some(query) = &request.query {
        uri.push('?');
        uri.push_str(query);
    }
    let mut built = http::Request::builder()
        .method(request.method)
        .uri(uri)
        .body(Body::Bytes(request.body))
        .map_err(|error| ChannelError::Config(error.to_string()))?;
    *built.headers_mut() = headers;
    Ok(built)
}
