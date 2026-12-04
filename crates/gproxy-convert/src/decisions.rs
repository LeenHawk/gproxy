//! Decisions across OpenAI and Gemini: one POST to the target's own
//! endpoint, request and response mapped by `transform::decisions`. The
//! probabilities are the selected upstream model's; nothing is recalibrated.
//! An upstream refusal of the whole request is returned as the upstream
//! sent it.

use crate::{Call, Converted, Host};
use gproxy_protocol::{
    Dialect, HttpBody, Operation, OperationKey, WireRequest, WireResponse,
    adapt::{JsonInvocation, invoke_json},
    codec::{CodecLimits, decode_json, encode_json},
    transform::{TransformError, TransformErrorKind, decisions as d},
    wire::{gemini::decisions as g, openai::decisions as o},
};
use http::Method;
use serde::{Serialize, de::DeserializeOwned};

fn codec(error: gproxy_protocol::codec::CodecError) -> TransformError {
    TransformError::with_source(
        if error.kind() == gproxy_protocol::codec::CodecErrorKind::Limit {
            TransformErrorKind::Limit
        } else {
            TransformErrorKind::InvalidInput
        },
        "client.body",
        error.to_string(),
        error,
    )
}

fn decode<T: DeserializeOwned>(body: &[u8], limits: CodecLimits) -> Result<T, TransformError> {
    decode_json(body, limits).map_err(codec)
}

fn success<T: Serialize>(
    status: http::StatusCode,
    headers: http::HeaderMap,
    body: &T,
    limits: CodecLimits,
) -> Result<Converted, TransformError> {
    let body = encode_json(body, limits).map_err(codec)?;
    Ok(Converted::Success(WireResponse {
        status,
        headers,
        body: HttpBody::Bytes(body),
    }))
}

pub(crate) async fn run<H: Host>(call: &Call<'_, H>) -> Result<Converted, TransformError> {
    let target = call.target;
    let client = call.client.dialect;
    let model = call.model()?;
    let endpoint = crate::endpoints::decisions_endpoint(target)?;
    let key = OperationKey {
        operation: Operation::CreateDecision,
        dialect: target,
    };
    let limits = call.limits;
    macro_rules! post {
        ($body:expr, $native:ty) => {{
            let request = WireRequest {
                method: Method::POST,
                path: endpoint.path.clone(),
                query: endpoint.query.clone(),
                headers: call.request.headers.clone(),
                body: $body,
            };
            match invoke_json::<_, _, $native>(call.upstream, &key, request, limits).await? {
                JsonInvocation::Rejected(response) => return Ok(Converted::Rejected(response)),
                JsonInvocation::Success(response) => response,
            }
        }};
    }
    match (client, target) {
        (Dialect::OpenAi, Dialect::Gemini) => {
            let input: o::CreateDecisionRequestBody = decode(call.body(), limits)?;
            let prepared = d::openai_to_gemini(input, model)?.value;
            let native = post!(prepared.request, g::CreateDecisionResponseBody);
            let mapped = d::gemini_response_to_openai(native.body, prepared.plan)?;
            success(native.status, native.headers, &mapped.value, limits)
        }
        (Dialect::Gemini, Dialect::OpenAi) => {
            let input: g::CreateDecisionRequestBody = decode(call.body(), limits)?;
            let prepared = d::gemini_to_openai(input, model)?.value;
            let native = post!(prepared.request, o::CreateDecisionResponseBody);
            let mapped = d::openai_response_to_gemini(native.body, prepared.plan)?;
            success(native.status, native.headers, &mapped.value, limits)
        }
        (client, target) => Err(TransformError::unsupported(
            "decisions",
            format!("no conversion from {client:?} to {target:?}"),
        )),
    }
}
