//! HTTP envelopes and state shared by the generation mappings. Native traffic
//! never enters this module.
mod base64;
mod request;
mod response;
mod stream;
mod tools;

use crate::{
    Applied as Report, ConversionError,
    state::{Turn, response_id},
};
use gpmux_ir::generation::{Field, StreamOptions};
use gpmux_protocol::{
    Dialect::{self, *},
    Operation,
    transport::{Body, Request, Response},
};
use http::{HeaderValue, Method, StatusCode, header::*};
use serde_json::{Value, json};
use stream::Options;

fn error(field: &str, reason: impl Into<String>) -> ConversionError {
    ConversionError {
        field: field.into(),
        reason: reason.into(),
        rule: None,
    }
}

fn id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

/// Only the selected attempt owns the reverse mapping.
pub struct Reply {
    client: Dialect,
    upstream: Dialect,
    options: Options,
}

pub(crate) fn prepare(
    source: Operation,
    target: Operation,
    mut request: Request,
    turn: Turn,
) -> Result<(Request, Reply), ConversionError> {
    let client = source.dialect();
    let upstream = target.dialect();
    let Body::Complete(bytes) = request.body else {
        return Err(error("body", "conversion requires a buffered request"));
    };
    let body: Value =
        serde_json::from_slice(&bytes).map_err(|_| error("body", "invalid request JSON"))?;
    let mut report = turn.applied;
    let mut input = request::decode(client, body, &mut report)?;
    let model = turn
        .client_model
        .or_else(|| input.model.take())
        .or_else(|| turn.model.clone())
        .ok_or_else(|| error("model", "missing model"))?;
    let native = turn.model.as_deref().unwrap_or(&model);
    input.model = Some(native.to_owned());
    let streaming = if client == Gemini {
        request.path.ends_with(":streamGenerateContent")
    } else {
        matches!(input.stream, Field::Value(true))
    };
    let include_usage = matches!(
        input.stream_options,
        Field::Value(StreamOptions {
            include_usage: Field::Value(true),
            ..
        })
    );
    let array = client == Gemini
        && streaming
        && !request
            .query
            .as_deref()
            .is_some_and(|q| q.split('&').any(|kv| kv == "alt=sse"));
    input.stream = Field::Value(streaming);
    if upstream == OpenAiChat && streaming {
        input.stream_options = Field::Value(StreamOptions {
            include_usage: Field::Value(true),
            ..Default::default()
        });
    }
    // The same fallback as v4 for targets without a published output limit.
    if upstream == Claude
        && !matches!(input.sampling.max_output_tokens, Field::Value(_))
        && !matches!(input.sampling.max_completion_tokens, Field::Value(_))
    {
        input.sampling.max_output_tokens = Field::Value(8192);
        report.defaulted("max_tokens", "Claude requires an output limit, using 8192");
    }
    if client == OpenAiResponses {
        tools::restore_history(&mut input, upstream, &turn.replay)?;
    }
    let tools = tools::Aliases::new(&input.tools, upstream)?;
    let encoded = request::encode(upstream, input, &mut report)?;
    request.method = Method::POST;
    request.query = None;
    request.headers.clear();
    request
        .headers
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    request.headers.insert(
        ACCEPT,
        HeaderValue::from_static(if streaming {
            "text/event-stream"
        } else {
            "application/json"
        }),
    );
    request.path = match upstream {
        OpenAiChat => "/v1/chat/completions".into(),
        OpenAiResponses => "/v1/responses".into(),
        Claude => {
            request
                .headers
                .insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
            "/v1/messages".into()
        }
        Gemini => {
            let model = native.strip_prefix("models/").unwrap_or(native);
            if model.is_empty()
                || model.contains(['?', '#', ':', '/', '\\'])
                || model.chars().any(char::is_whitespace)
            {
                return Err(error("model", "invalid Gemini model path"));
            }
            let action = if streaming {
                request.query = Some("alt=sse".into());
                "streamGenerateContent"
            } else {
                "generateContent"
            };
            format!("/v1beta/models/{model}:{action}")
        }
        OpenAi => return Err(error("operation", "not a generation protocol")),
    };
    request.body = Body::Complete(encoded.to_string().into());
    let response_id = match client {
        OpenAiChat => id("chatcmpl-"),
        Claude => id("msg_"),
        Gemini => id(""),
        OpenAiResponses => response_id(),
        OpenAi => return Err(error("operation", "not a generation protocol")),
    };
    let options = Options {
        model,
        stream: streaming,
        include_usage,
        response_id,
        document_limit: turn.limit,
        event_limit: turn.event_limit,
        replay: turn.replay,
        report,
        tools,
        array,
    };
    Ok((
        request,
        Reply {
            client,
            upstream,
            options,
        },
    ))
}

impl Reply {
    pub async fn translate(self, response: Response) -> Result<Response, ConversionError> {
        if !response.status.is_success() {
            return Ok(failure(self.client, response));
        }
        stream::translate(self.upstream, self.client, response, self.options).await
    }
}

/// HTTP failures have already gone through the executor's retry decision.
/// Never expose a gateway credential failure as a bad client key.
fn failure(client: Dialect, mut response: Response) -> Response {
    let code = response.status.as_u16();
    let (kind, google) = match code {
        400 | 422 => ("invalid_request_error", "INVALID_ARGUMENT"),
        404 => ("not_found_error", "NOT_FOUND"),
        413 => ("request_too_large", "RESOURCE_EXHAUSTED"),
        429 => ("rate_limit_error", "RESOURCE_EXHAUSTED"),
        503 | 529 => ("overloaded_error", "UNAVAILABLE"),
        _ => ("api_error", "INTERNAL"),
    };
    let auth = matches!(code, 401 | 403);
    response.status = match code {
        401 | 403 => StatusCode::BAD_GATEWAY,
        529 if client != Claude => StatusCode::SERVICE_UNAVAILABLE,
        503 if client == Claude => StatusCode::from_u16(529).unwrap(),
        _ => response.status,
    };
    let body = match &response.body {
        Body::Complete(bytes) if !auth => serde_json::from_slice::<Value>(bytes).ok(),
        _ => None,
    };
    let message = body
        .as_ref()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.get("message")))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            response
                .status
                .canonical_reason()
                .unwrap_or("Upstream error")
        });
    let json = match client {
        Claude => json!({"type":"error","error":{"type":kind,"message":message}}),
        Gemini => {
            json!({"error":{"code":response.status.as_u16(),"status":google,"message":message}})
        }
        _ => json!({"error":{"message":message,"type":kind,"param":null,"code":null}}),
    };
    let retry = response.headers.remove(RETRY_AFTER);
    response.headers.clear();
    if let Some(retry) = retry {
        response.headers.insert(RETRY_AFTER, retry);
    }
    response
        .headers
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response.body = Body::Complete(json.to_string().into());
    response
}
