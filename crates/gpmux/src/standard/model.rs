//! Places the routed model everywhere the core leaves it to the channel.

use crate::{
    channel::{Failure, Target},
    protocol::{Dialect, OperationKind},
    transport::{Body, Request},
};
use bytes::Bytes;
use http::header::{CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn rejected(reason: &'static str) -> Failure {
    Failure::InvalidResponse(reason.into())
}

/// Replaces `model` parameters and drops the parameters named in `remove`.
pub(super) fn query(
    query: &mut Option<String>,
    model: Option<&str>,
    remove: &[&str],
) -> Result<(), Failure> {
    let Some(raw) = query.as_deref() else {
        return Ok(());
    };
    let touched = form_urlencoded::parse(raw.as_bytes())
        .any(|(name, _)| name == "model" || remove.contains(&name.as_ref()));
    if !touched {
        return Ok(());
    }
    let mut pairs = form_urlencoded::Serializer::new(String::new());
    for (name, value) in form_urlencoded::parse(raw.as_bytes()) {
        if name == "model" {
            let model = model.ok_or_else(|| rejected("unrouted model in query"))?;
            pairs.append_pair("model", model);
        } else if !remove.contains(&name.as_ref()) {
            pairs.append_pair(&name, &value);
        }
    }
    *query = Some(pairs.finish()).filter(|query| !query.is_empty());
    Ok(())
}

pub(super) fn path(target: &Target, path: &mut String) {
    use OperationKind as Kind;
    let Some(model) = &target.model else {
        return;
    };
    let kind = target.operation.kind();
    let gemini = target.operation.dialect() == Dialect::Gemini;
    let method = gemini
        && matches!(
            kind,
            Kind::GenerateContent
                | Kind::CountTokens
                | Kind::CreateEmbedding
                | Kind::BatchEmbedContents
                | Kind::CreateDecision
                | Kind::CreateVideo
        );
    if kind != Kind::GetModel && !method {
        return;
    }
    let Some(start) = path.find("/models/").map(|at| at + "/models/".len()) else {
        return;
    };
    let rest = &path[start..];
    let mut end = rest.find('/').unwrap_or(rest.len());
    if method {
        end = rest[..end].rfind(':').unwrap_or(end);
    }
    let model = if gemini {
        model.strip_prefix("models/").unwrap_or(model)
    } else {
        model
    };
    let encoded = utf8_percent_encode(model, SEGMENT).to_string();
    path.replace_range(start..start + end, &encoded);
}

/// The core rewrites a top-level JSON `model`. This handles nested selectors
/// and multipart forms.
pub(super) async fn body(target: &Target, request: &mut Request) -> Result<(), Failure> {
    use OperationKind as Kind;
    let kind = target.operation.kind();
    let gemini = target.operation.dialect() == Dialect::Gemini;
    let session = matches!(
        kind,
        Kind::CreateLiveSession
            | Kind::CreateLiveCall
            | Kind::CreateRealtimeCall
            | Kind::CreateRealtimeClientSecret
            | Kind::CreateRealtimeTranslationClientSecret
    );
    let nested = session
        || gemini
            && matches!(
                kind,
                Kind::CountTokens
                    | Kind::CreateEmbedding
                    | Kind::BatchEmbedContents
                    | Kind::CreateVoice
            );
    let form = matches!(
        kind,
        Kind::EditImage
            | Kind::CreateVideo
            | Kind::CreateVoice
            | Kind::CreateTranscription
            | Kind::CreateTranslation
            | Kind::CreateRealtimeCall
            | Kind::CreateLiveCall
    );
    if !nested && !form {
        return Ok(());
    }
    let content_type = match request.headers.get(CONTENT_TYPE) {
        Some(value) => value
            .to_str()
            .map_err(|_| rejected("invalid content type"))?,
        None => "application/json",
    };
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    let multipart = mime.eq_ignore_ascii_case("multipart/form-data");
    let json = mime.eq_ignore_ascii_case("application/json") || mime.ends_with("+json");
    if !(multipart && form || json && nested) {
        return Ok(());
    }
    if request.headers.contains_key(CONTENT_ENCODING) {
        return Err(rejected("encoded request body is not supported"));
    }
    let Body::Complete(bytes) = &mut request.body else {
        return Err(rejected("streaming request body is not supported"));
    };
    if bytes.is_empty() {
        return Ok(());
    }
    let model = target.model.as_deref();
    *bytes = if multipart {
        rewrite_form(content_type, bytes.clone(), model).await?
    } else {
        let mut value = parse(bytes)?;
        if session {
            set(value.get_mut("session"), model)?;
        } else {
            let resource =
                model.map(|m| format!("models/{}", m.strip_prefix("models/").unwrap_or(m)));
            let resource = resource.as_deref();
            match kind {
                Kind::CreateEmbedding => set(Some(&mut value), resource)?,
                Kind::CountTokens => set(value.get_mut("generateContentRequest"), resource)?,
                Kind::CreateVoice => set(value.get_mut("voice"), model)?,
                _ => {
                    if let Some(requests) = value.get_mut("requests").and_then(Value::as_array_mut)
                    {
                        for item in requests {
                            set(Some(item), resource)?;
                        }
                    }
                }
            }
        }
        encode(&value)?
    };
    request.headers.remove(CONTENT_LENGTH);
    Ok(())
}

fn parse(bytes: &[u8]) -> Result<Value, Failure> {
    serde_json::from_slice(bytes).map_err(|_| rejected("invalid JSON request body"))
}

fn encode(value: &Value) -> Result<Bytes, Failure> {
    serde_json::to_vec(value)
        .map(Bytes::from)
        .map_err(|_| rejected("invalid JSON request body"))
}

fn set(object: Option<&mut Value>, model: Option<&str>) -> Result<(), Failure> {
    if let Some(field) = object.and_then(|object| object.get_mut("model")) {
        let model = model.ok_or_else(|| rejected("unrouted model in request body"))?;
        *field = Value::String(model.to_owned());
    }
    Ok(())
}

/// Re-emits exactly the parsed parts, so the upstream cannot see a selector
/// that was skipped as preamble or epilogue.
async fn rewrite_form(
    content_type: &str,
    bytes: Bytes,
    model: Option<&str>,
) -> Result<Bytes, Failure> {
    let invalid = |_| rejected("invalid multipart request body");
    let boundary = multer::parse_boundary(content_type).map_err(invalid)?;
    let mut out = Vec::with_capacity(bytes.len() + 128);
    let stream = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(bytes)]);
    let mut form = multer::Multipart::new(stream, boundary.clone());
    let (mut models, mut sessions) = (0, 0);
    while let Some(field) = form.next_field().await.map_err(invalid)? {
        let headers = field.headers().clone();
        // Refuse dispositions that parsers disagree about.
        let mut dispositions = headers.get_all(CONTENT_DISPOSITION).iter();
        let plain = dispositions
            .next()
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                let value = value.to_ascii_lowercase();
                let names = value
                    .split(';')
                    .filter_map(|part| part.split_once('='))
                    .filter(|(key, _)| key.trim() == "name")
                    .count();
                names == 1 && !value.contains("name*") && !value.contains('\\')
            });
        if !plain || dispositions.next().is_some() {
            return Err(rejected("unsupported multipart disposition"));
        }
        let name = field.name().map(str::to_owned);
        let mut data = field.bytes().await.map_err(invalid)?;
        match name.as_deref() {
            Some("model") => {
                models += 1;
                let model = model.ok_or_else(|| rejected("unrouted model in request body"))?;
                data = Bytes::copy_from_slice(model.as_bytes());
            }
            Some("session") => {
                sessions += 1;
                let mut value = parse(&data)?;
                set(Some(&mut value), model)?;
                data = encode(&value)?;
            }
            _ => {}
        }
        if models > 1 || sessions > 1 {
            return Err(rejected("duplicate multipart selector"));
        }
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        for (name, value) in &headers {
            if name != CONTENT_LENGTH {
                out.extend_from_slice(name.as_str().as_bytes());
                out.extend_from_slice(b": ");
                out.extend_from_slice(value.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(&data);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(out.into())
}
