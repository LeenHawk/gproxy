//! Common HTTP envelopes for the operation-specific mappings.
//! Target headers and URLs are constructed afresh. Authentication and
//! provider-specific options belong to the selected channel.
use crate::{ConversionError, codec};
use bytes::Bytes;
use gyrcora_protocol::{
    Operation,
    transport::{Body, Request, Response},
};
use http::{HeaderValue, Method, header};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Serialize, de::DeserializeOwned};

pub(crate) use crate::generation::{error, id};

pub(crate) fn pick(supported: &[Operation], ordered: &[Operation]) -> Option<Operation> {
    ordered.iter().copied().find(|op| supported.contains(op))
}

pub(crate) fn bytes(body: &Body) -> Result<&Bytes, ConversionError> {
    match body {
        Body::Complete(bytes) => Ok(bytes),
        Body::Stream(_) => Err(error("body", "conversion requires a buffered body")),
    }
}

pub(crate) fn parse<T: DeserializeOwned>(body: &Body) -> Result<T, ConversionError> {
    serde_json::from_slice(bytes(body)?)
        .map_err(|_| error("body", "invalid JSON or unexpected fields"))
}

pub(crate) fn request(method: Method, path: impl Into<String>, body: Body) -> Request {
    let mut headers = http::HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    Request {
        method,
        path: path.into(),
        query: None,
        headers,
        body,
    }
}

fn json<T: Serialize + ?Sized>(value: &T) -> Result<Body, ConversionError> {
    let bytes = serde_json::to_vec(value).map_err(|_| error("body", "cannot encode JSON"))?;
    Ok(Body::Complete(bytes.into()))
}

pub(crate) fn json_request<T: Serialize + ?Sized>(
    path: impl Into<String>,
    value: &T,
) -> Result<Request, ConversionError> {
    let mut request = request(Method::POST, path, json(value)?);
    request.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Ok(request)
}

pub(crate) fn json_response<T: Serialize + ?Sized>(
    mut response: Response,
    value: &T,
) -> Result<Response, ConversionError> {
    response.body = json(value)?;
    for name in [
        header::CONTENT_LENGTH,
        header::CONTENT_ENCODING,
        header::TRANSFER_ENCODING,
        header::ETAG,
        header::ACCEPT_RANGES,
        header::CONTENT_DISPOSITION,
        header::LOCATION,
    ] {
        response.headers.remove(name);
    }
    response.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Ok(response)
}

pub(crate) async fn collect(
    mut response: Response,
    limit: usize,
) -> Result<Response, ConversionError> {
    if response
        .headers
        .get(header::CONTENT_ENCODING)
        .is_some_and(|v| v != "identity")
    {
        return Err(error("content-encoding", "compressed upstream response"));
    }
    let bytes = codec::collect(response.body, limit)
        .await
        .map_err(|e| error("response", e.to_string()))?;
    response.body = Body::Complete(bytes);
    Ok(response)
}

pub(crate) fn segment(s: &str) -> String {
    const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    utf8_percent_encode(s, ESCAPE).to_string()
}

/// Voices of OpenAI. Any other name is taken for a voice of Gemini, and each
/// target falls back to its default for a voice it does not have.
pub(crate) fn openai_voice(name: &str) -> bool {
    const VOICES: [&str; 13] = [
        "alloy", "ash", "ballad", "cedar", "coral", "echo", "fable", "marin", "nova", "onyx",
        "sage", "shimmer", "verse",
    ];
    VOICES.contains(&name)
}
