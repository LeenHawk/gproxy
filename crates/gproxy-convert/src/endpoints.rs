//! Native method paths the conversion targets are posted to. Passthrough uses
//! the client's own path; conversion has to know where the target dialect's
//! operation lives.

use gproxy_protocol::{Dialect, adapt::generate::Endpoint, transform::TransformError};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};

const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'/')
    .add(b'?')
    .add(b'#')
    .add(b':')
    .add(b'%');

// Model names may contain namespace/path separators; file ids remain segments.
const MODEL_PATH: &AsciiSet = &PATH_SEGMENT.remove(b'/');

/// The generation endpoint for `dialect`. Gemini carries the model in the
/// path and selects streaming by method; the others use a body flag.
pub fn generate_endpoint(
    dialect: Dialect,
    model: &str,
    stream: bool,
) -> Result<Endpoint, TransformError> {
    match dialect {
        Dialect::OpenAi => Endpoint::new("/v1/responses"),
        Dialect::GeminiInteractions => Endpoint::new("/v1beta/interactions"),
        Dialect::OpenAiChat => Endpoint::new("/v1/chat/completions"),
        Dialect::Claude => Endpoint::new("/v1/messages"),
        Dialect::Gemini => {
            let model = utf8_percent_encode(model, MODEL_PATH);
            let method = if stream {
                "streamGenerateContent"
            } else {
                "generateContent"
            };
            let mut endpoint = Endpoint::new(format!("/v1beta/models/{model}:{method}"))?;
            if stream {
                endpoint.query = Some("alt=sse".into());
            }
            Ok(endpoint)
        }
        Dialect::OpenAiResponsesWebSocket => Err(TransformError::unsupported(
            "endpoint",
            "the Responses WebSocket dialect has no HTTP generation path",
        )),
    }
}

/// The count-tokens endpoint for `dialect`. OpenAI is deliberately not a
/// count-tokens target: the Responses input-token endpoint is not converted to.
pub fn count_tokens_endpoint(dialect: Dialect, model: &str) -> Result<Endpoint, TransformError> {
    match dialect {
        Dialect::Claude => Endpoint::new("/v1/messages/count_tokens"),
        Dialect::Gemini => {
            let model = utf8_percent_encode(model, MODEL_PATH);
            Endpoint::new(format!("/v1beta/models/{model}:countTokens"))
        }
        other => Err(TransformError::unsupported(
            "endpoint",
            format!("{other:?} is not a count-tokens conversion target"),
        )),
    }
}

/// The Decisions endpoint for `dialect`. Both carry the model in the body.
pub fn decisions_endpoint(dialect: Dialect) -> Result<Endpoint, TransformError> {
    match dialect {
        Dialect::OpenAi => Endpoint::new("/v1/decisions"),
        Dialect::Gemini => Endpoint::new("/v1beta/decisions"),
        other => Err(TransformError::unsupported(
            "endpoint",
            format!("{other:?} has no Decisions endpoint"),
        )),
    }
}

/// The model directory path for `dialect`.
pub fn list_models_path(dialect: Dialect) -> Result<&'static str, TransformError> {
    match dialect {
        Dialect::OpenAi | Dialect::OpenAiChat | Dialect::Claude => Ok("/v1/models"),
        Dialect::Gemini => Ok("/v1beta/models"),
        Dialect::GeminiInteractions | Dialect::OpenAiResponsesWebSocket => {
            Err(TransformError::unsupported(
                "endpoint",
                "this generation dialect has no model directory path",
            ))
        }
    }
}

/// The single-model path for `dialect`; `id` is the bare model id without a
/// Gemini `models/` resource prefix.
pub fn get_model_path(dialect: Dialect, id: &str) -> Result<String, TransformError> {
    let base = list_models_path(dialect)?;
    Ok(format!("{base}/{}", utf8_percent_encode(id, MODEL_PATH)))
}

/// The embeddings endpoint for `dialect` as a body-less request template.
/// Gemini carries the model in the path and distinguishes single from batch
/// by method name; OpenAI has one path whose body carries the model.
pub fn embedding_template(
    dialect: Dialect,
    model: &str,
    batch: bool,
) -> Result<gproxy_protocol::WireRequest<()>, TransformError> {
    let path = match dialect {
        Dialect::OpenAi | Dialect::OpenAiChat => "/v1/embeddings".to_owned(),
        Dialect::Gemini => {
            let model = utf8_percent_encode(model, MODEL_PATH);
            let method = if batch {
                "batchEmbedContents"
            } else {
                "embedContent"
            };
            format!("/v1beta/models/{model}:{method}")
        }
        Dialect::Claude | Dialect::GeminiInteractions | Dialect::OpenAiResponsesWebSocket => {
            return Err(TransformError::unsupported(
                "endpoint",
                format!("{dialect:?} has no embeddings path"),
            ));
        }
    };
    Ok(gproxy_protocol::WireRequest {
        method: http::Method::POST,
        path,
        query: None,
        headers: http::HeaderMap::new(),
        body: (),
    })
}

/// The files collection for `dialect`: list and multipart upload post here,
/// retrieve/delete append the file id.
pub fn files_endpoint(dialect: Dialect) -> Result<Endpoint, TransformError> {
    match dialect {
        Dialect::OpenAi | Dialect::OpenAiChat | Dialect::Claude => Endpoint::new("/v1/files"),
        Dialect::Gemini => Endpoint::new("/v1beta/files"),
        Dialect::GeminiInteractions | Dialect::OpenAiResponsesWebSocket => Err(
            TransformError::unsupported("endpoint", "this generation dialect has no files path"),
        ),
    }
}

/// Gemini's resumable upload start path; the session URL comes from upstream.
pub fn gemini_upload_endpoint() -> Result<Endpoint, TransformError> {
    Endpoint::new("/upload/v1beta/files")
}

/// One file's own path (retrieve/delete): the collection plus the bare id.
pub fn file_endpoint(dialect: Dialect, id: &str) -> Result<Endpoint, TransformError> {
    let collection = files_endpoint(dialect)?;
    let id = utf8_percent_encode(id, PATH_SEGMENT);
    Endpoint::new(format!("{}/{id}", collection.path))
}

/// One file's content download. Gemini files are input-only upstream.
pub fn file_content_endpoint(dialect: Dialect, id: &str) -> Result<Endpoint, TransformError> {
    match dialect {
        Dialect::OpenAi | Dialect::OpenAiChat | Dialect::Claude => {
            let id = utf8_percent_encode(id, PATH_SEGMENT);
            Endpoint::new(format!("/v1/files/{id}/content"))
        }
        Dialect::Gemini => Err(TransformError::unsupported(
            "endpoint",
            "Gemini files cannot be downloaded",
        )),
        Dialect::GeminiInteractions | Dialect::OpenAiResponsesWebSocket => Err(
            TransformError::unsupported("endpoint", "this generation dialect has no files path"),
        ),
    }
}
