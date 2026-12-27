//! Native responses to IR, one decoder per upstream protocol.
pub(super) mod chat;
pub(super) mod claude;
pub(super) mod gemini;
pub(super) mod responses;

use super::{Report, Result, cite, error, fields, items, media, usage};
use gyrcora_ir::generation::GenerationError;
use serde_json::Value;

/// Upstreams also report failures inside a successful HTTP response.
pub(super) fn failure(body: &Value) -> Option<GenerationError> {
    let failure = body.get("error").filter(|error| !error.is_null())?;
    let field = |name: &str| match failure.get(name)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    // Gemini names the failure in `status` and repeats the HTTP status in `code`.
    Some(GenerationError {
        code: field("status")
            .or_else(|| field("code"))
            .or_else(|| field("type")),
        message: field("message")
            .or_else(|| failure.as_str().map(str::to_owned))
            .unwrap_or_else(|| "the upstream response failed without details".into()),
        parameter: field("param"),
    })
}
