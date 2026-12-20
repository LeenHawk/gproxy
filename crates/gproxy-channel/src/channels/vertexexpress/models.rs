//! The built-in model table. Express mode has no model directory a key can
//! read (the express REST surface is only countTokens, generateContent and
//! streamGenerateContent), so listing and lookup are answered locally.

use gproxy_protocol::{HttpBody, Operation, WireResponse, connection::Bytes};
use gproxy_upstream::UpstreamError;
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};

/// `(id, display name, input token limit, output token limit)`.
///
/// Google's current generateContent models, as of 2026-12-11, with Gemini
/// Helium (GA 2026-12-18) added on 2026-12-20: the GA and
/// preview Gemini text and image models on the Gemini platform model pages
/// (`docs.cloud.google.com/gemini/platform/models/gemini/*`), with their
/// published limits. The express mode overview still lists the Gemini 2.5
/// text models, which retired on 2026-10-20 (model versions page), so it is
/// not used as the source. Left out: Live, TTS, transcription, translation,
/// video (Omni, Veo), embeddings and the allowlisted cyber variants.
pub const MODELS: &[(&str, &str, u32, u32)] = &[
    ("gemini-helium", "Gemini Helium", 1_048_576, 1_048_576),
    ("gemini-4-neon", "Gemini 4 Neon", 1_048_576, 1_048_576),
    ("gemini-4-hydrogen", "Gemini 4 Hydrogen", 1_048_576, 1_048_576),
    ("gemini-4-carbon", "Gemini 4 Carbon", 1_048_576, 1_048_576),
    ("gemini-4-argon", "Gemini 4 Argon", 1_048_576, 1_048_576),
    ("gemini-3.8-flash", "Gemini 3.8 Flash", 1_048_576, 65_536),
    ("gemini-3.7-flash", "Gemini 3.7 Flash", 1_048_576, 65_536),
    ("gemini-3.6-flash", "Gemini 3.6 Flash", 1_048_576, 65_536),
    ("gemini-3.5-flash", "Gemini 3.5 Flash", 1_048_576, 65_536),
    ("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite", 1_048_576, 65_536),
    ("gemini-3.1-flash-lite", "Gemini 3.1 Flash-Lite", 1_048_576, 65_536),
    ("gemini-3.1-pro-preview", "Gemini 3.1 Pro Preview", 1_048_576, 65_536),
    ("gemini-3-flash-preview", "Gemini 3 Flash Preview", 1_048_576, 65_536),
    ("gemini-nano-banana-3", "Nano Banana 3", 131_072, 65_536),
    ("gemini-nano-banana-2.1", "Nano Banana 2.1", 131_072, 32_768),
    ("gemini-3-pro-image", "Gemini 3 Pro Image", 65_536, 32_768),
    ("gemini-3.1-flash-image", "Gemini 3.1 Flash Image", 131_072, 32_768),
    ("gemini-3.1-flash-lite-image", "Gemini 3.1 Flash-Lite Image", 65_536, 4_096),
    ("gemini-2.5-flash-image", "Gemini 2.5 Flash Image", 32_768, 32_768),
];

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

fn entry(&(id, name, input, output): &(&str, &str, u32, u32)) -> Value {
    json!({
        "name": format!("models/{id}"),
        "baseModelId": id,
        "displayName": name,
        "inputTokenLimit": input,
        "outputTokenLimit": output,
        "supportedGenerationMethods": ["generateContent", "streamGenerateContent", "countTokens"],
    })
}

/// Answer `GET /v1beta/models` or `/v1beta/models/{id}` from [`MODELS`].
pub(super) fn reply(operation: Operation, path: &str) -> Result<WireResponse<HttpBody>, UpstreamError> {
    if operation == Operation::ListModels {
        let models = MODELS.iter().map(entry).collect::<Vec<_>>();
        return local_json(StatusCode::OK, &json!({ "models": models }));
    }
    let wanted = path
        .rsplit_once("models/")
        .map(|(_, id)| id.split([':', '?']).next().unwrap_or(id))
        .unwrap_or_default();
    match MODELS.iter().find(|(id, ..)| *id == wanted) {
        Some(model) => local_json(StatusCode::OK, &entry(model)),
        None => local_json(
            StatusCode::NOT_FOUND,
            &json!({"error": {
                "code": 404,
                "status": "NOT_FOUND",
                "message": format!("Model `{wanted}` is not served in Vertex AI express mode"),
            }}),
        ),
    }
}
