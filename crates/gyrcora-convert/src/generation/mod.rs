//! HTTP envelopes and state shared by the generation mappings. Native traffic
//! never enters this module.
pub(crate) mod base64;
pub(crate) mod hosted;
pub(crate) mod overflow;
pub(crate) mod request;
pub(crate) mod response;
mod settings;
pub(crate) mod signatures;
pub(crate) mod stream;
pub(crate) mod tools;

pub(crate) use crate::Applied as Report;
use crate::{
    ConversionError,
    state::{Turn, response_id},
};
use gyrcora_ir::generation::{Field, Format, Input, Output, StreamOptions};
use gyrcora_protocol::{
    Dialect::{self, *},
    Operation,
    transport::{Body, Request, Response},
};
use http::{HeaderValue, Method, StatusCode, header::*};
use serde_json::{Value, json};
pub(crate) use stream::Options;

pub(crate) fn error(field: &str, reason: impl Into<String>) -> ConversionError {
    ConversionError {
        field: field.into(),
        reason: reason.into(),
        rule: None,
    }
}

pub(crate) fn id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

/// Codecs of an operation that shares its dialect with another one, but neither its
/// documents nor its events.
pub(crate) struct Wire {
    pub path: &'static str,
    pub response_id: &'static str,
    pub decode_request: fn(Value, &mut Report) -> Result<Input, ConversionError>,
    pub encode_request: fn(Input, &mut Report) -> Result<Value, ConversionError>,
    pub decode_response: fn(Value, &mut Report) -> Result<Output, ConversionError>,
    pub encode_response: fn(Output, &Options, &mut Report) -> Result<Value, ConversionError>,
    pub decoder: fn() -> Box<dyn stream::decode::Decode>,
    pub encoder: fn() -> Box<dyn stream::encode::Encode>,
}

/// Restrictions declared by the selected channel for a generation exchange.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Requirements {
    pub function_tools_only: bool,
    pub stream_only: bool,
}

/// Sides without a wire of their own use the codecs of their dialect.
#[derive(Clone, Copy, Default)]
pub(crate) struct Wires {
    pub client: Option<&'static Wire>,
    pub upstream: Option<&'static Wire>,
    pub requirements: Requirements,
}

/// One reserved response and the receipt to close after consuming its body.
pub struct CandidateResponse {
    pub response: Response,
    pub settle: futures_util::future::BoxFuture<
        'static,
        Result<(), gyrcora_protocol::transport::StreamError>,
    >,
}
pub type CandidateJob = futures_util::future::BoxFuture<
    'static,
    Result<CandidateResponse, gyrcora_protocol::transport::StreamError>,
>;

/// Only the selected attempt owns the reverse mapping.
pub struct Reply {
    client: Dialect,
    upstream: Dialect,
    options: Options,
    calls: u32,
}

pub(crate) fn prepare(
    requirements: Requirements,
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply), ConversionError> {
    prepare_with(
        Wires {
            requirements,
            ..Default::default()
        },
        source,
        target,
        request,
        turn,
    )
}

pub(crate) fn prepare_with(
    wires: Wires,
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
    let mut body: Value =
        serde_json::from_slice(&bytes).map_err(|_| error("body", "invalid request JSON"))?;
    // A native Chat channel that accepts only functions needs a tool mapping.
    // Leave its other controls, including vendor extensions, on their own wire.
    let passthrough = if source == target && client == OpenAiChat {
        let original = body
            .as_object_mut()
            .ok_or_else(|| error("body", "expected an object"))?;
        let mut fields = serde_json::Map::new();
        for key in [
            "model",
            "messages",
            "tools",
            "functions",
            "function_call",
            "tool_choice",
            "parallel_tool_calls",
            "stream",
            "stream_options",
        ] {
            if let Some(value) = original.remove(key) {
                fields.insert(key.to_owned(), value);
            }
        }
        Some(std::mem::replace(original, fields))
    } else {
        None
    };
    let settings = match client {
        OpenAiResponses if wires.client.is_none() => settings::Settings::of(&body),
        _ => Default::default(),
    };
    let searchable = match wires.client {
        Some(_) => Default::default(),
        None => hosted::Searchable::new(client, &body),
    };
    let mut report = turn.applied;
    let mut input = match wires.client {
        Some(wire) => (wire.decode_request)(body, &mut report)?,
        None => request::decode(client, body, &mut report)?,
    };
    let model = turn
        .client_model
        .or_else(|| input.model.take())
        .or_else(|| turn.model.clone())
        .ok_or_else(|| error("model", "missing model"))?;
    let native = turn.model.as_deref().unwrap_or(&model);
    input.model = Some(native.to_owned());
    let generate_content = client == Gemini && wires.client.is_none();
    let streaming = if generate_content {
        request.path.ends_with(":streamGenerateContent")
    } else if wires.client.is_some() && !matches!(input.stream, Field::Value(_)) {
        request.query.as_deref().is_some_and(|q| {
            form_urlencoded::parse(q.as_bytes())
                .any(|(name, value)| name == "stream" && value == "true")
        }) || request
            .headers
            .get(ACCEPT)
            .is_some_and(|v| v.as_bytes().windows(17).any(|s| s == b"text/event-stream"))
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
    let array = generate_content
        && streaming
        && !request
            .query
            .as_deref()
            .is_some_and(|q| q.split('&').any(|kv| kv == "alt=sse"));
    let calls = match input.sampling.candidates {
        Field::Value(0) => return Err(error("candidates", "expected a positive candidate count")),
        Field::Value(n)
            if n > 1 && (wires.upstream.is_some() || !request::accepts_count(upstream, native)) =>
        {
            input.sampling.candidates = Field::Absent;
            report.split("sampling.candidates", "one generation per candidate");
            n
        }
        _ => 1,
    };
    let upstream_stream = streaming || wires.requirements.stream_only;
    input.stream = Field::Value(upstream_stream);
    let structured = matches!(
        input.output.format,
        Field::Value(Format::JsonObject | Format::JsonSchema { .. })
    );
    if upstream == OpenAiChat && upstream_stream {
        input.stream_options = Field::Value(StreamOptions {
            include_usage: Field::Value(true),
            ..Default::default()
        });
    }
    if upstream == Claude
        && !matches!(input.sampling.max_output_tokens, Field::Value(_))
        && !matches!(input.sampling.max_completion_tokens, Field::Value(_))
    {
        input.sampling.max_output_tokens = Field::Value(32_768);
        report.defaulted("max_tokens", "Claude requires an output limit, using 32768");
    }
    let encrypted = matches!(
        &input.reasoning,
        Field::Value(reasoning)
            if matches!(reasoning.include_encrypted_content, Field::Value(true))
    );
    signatures::restore(&mut input, client, upstream, &turn.replay, &report);
    if client == OpenAiResponses {
        tools::restore_history(&mut input, upstream, &turn.replay, &report)?;
    }
    signatures::request(&mut input, client, upstream);
    // Kept material goes by the client's names, which the binding replaces.
    let tools = tools::lower(
        &mut input,
        upstream,
        wires.requirements.function_tools_only,
        &mut report,
    );
    let mut encoded = match wires.upstream {
        Some(wire) => (wire.encode_request)(input, &mut report)?,
        None => request::encode_lowered(upstream, input, &mut report)?,
    };
    if let Some(fields) = passthrough {
        encoded
            .as_object_mut()
            .expect("Chat request object")
            .extend(fields);
    }
    request.method = Method::POST;
    if source != target {
        request.query = None;
        request.headers.clear();
    } else {
        request.headers.remove(CONTENT_LENGTH);
    }
    request
        .headers
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    request.headers.insert(
        ACCEPT,
        HeaderValue::from_static(if upstream_stream {
            "text/event-stream"
        } else {
            "application/json"
        }),
    );
    request.path = match upstream {
        _ if let Some(wire) = wires.upstream => wire.path.into(),
        OpenAiChat => "/v1/chat/completions".into(),
        OpenAiResponses => "/v1/responses".into(),
        Claude => {
            request
                .headers
                .insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
            if request::mcp::is_used(&encoded) {
                let beta = HeaderValue::from_static(request::mcp::BETA);
                request.headers.insert("anthropic-beta", beta);
            }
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
            let action = if upstream_stream {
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
        _ if let Some(wire) = wires.client => id(wire.response_id),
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
        encrypted,
        response_id,
        document_limit: turn.limit,
        event_limit: turn.event_limit,
        replay: turn.replay,
        report,
        tools,
        searchable,
        array,
        structured,
        wires,
        settings,
    };
    Ok((
        request,
        Reply {
            client,
            upstream,
            options,
            calls,
        },
    ))
}

impl Reply {
    /// Announce a background job before the first upstream token. Subsequent
    /// events and replay material must use the same client-visible ID.
    pub fn background(&mut self, id: &str) -> Result<Value, ConversionError> {
        self.options.response_id = id.to_owned();
        if self.options.wires.client.is_some() {
            return Ok(crate::interactions::envelope(&self.options, None));
        }
        let output = Output {
            status: Some(gyrcora_ir::generation::Status::InProgress),
            ..Default::default()
        };
        let mut body =
            response::encode(self.client, output, &self.options, &mut Report::default())?;
        self.options.settings.clone().apply(&mut body);
        body["background"] = true.into();
        Ok(body)
    }

    /// Native multi-choice operations use a single call.
    pub fn calls(&self) -> u32 {
        self.calls
    }

    /// The executor admits each call independently. A slot stays occupied
    /// through the final record and settlement, including for streaming calls.
    pub async fn translate_many(
        self,
        jobs: impl Iterator<Item = CandidateJob> + Send + 'static,
        width: usize,
    ) -> Result<Response, ConversionError> {
        stream::fanout::translate(
            self.upstream,
            self.client,
            self.options,
            self.calls,
            jobs,
            width,
        )
        .await
    }

    pub async fn translate(self, response: Response) -> Result<Response, ConversionError> {
        if !response.status.is_success() {
            let response = failure(self.client, response);
            return Ok(stream::refuse(self.client, response, self.options));
        }
        if self.calls > 1 {
            return Err(error("candidates", "missing additional generation calls"));
        }
        stream::translate(self.upstream, self.client, response, self.options).await
    }
}

/// HTTP failures have already gone through the executor's retry decision.
/// Never expose a gateway credential failure as a bad client key.
pub(crate) fn failure(client: Dialect, mut response: Response) -> Response {
    let code = response.status.as_u16();
    let auth = matches!(code, 401 | 403);
    let body = match &response.body {
        Body::Complete(bytes) if !auth => serde_json::from_slice::<Value>(bytes).ok(),
        _ => None,
    };
    let detail = body.as_ref().map(|body| {
        body.get("error")
            .filter(|error| error.is_object())
            .unwrap_or(body)
    });
    let overflow = response.status.is_client_error() && detail.is_some_and(overflow::refused);
    if overflow {
        response.status = StatusCode::BAD_REQUEST;
    }
    let (kind, google) = match response.status.as_u16() {
        400 | 422 => ("invalid_request_error", "INVALID_ARGUMENT"),
        404 => ("not_found_error", "NOT_FOUND"),
        413 => ("request_too_large", "RESOURCE_EXHAUSTED"),
        429 => ("rate_limit_error", "RESOURCE_EXHAUSTED"),
        503 | 529 => ("overloaded_error", "UNAVAILABLE"),
        _ => ("api_error", "INTERNAL"),
    };
    response.status = match code {
        401 | 403 => StatusCode::BAD_GATEWAY,
        529 if client != Claude => StatusCode::SERVICE_UNAVAILABLE,
        503 if client == Claude => StatusCode::from_u16(529).unwrap(),
        _ => response.status,
    };
    let message = detail
        .and_then(|detail| detail["message"].as_str())
        .unwrap_or_else(|| {
            response
                .status
                .canonical_reason()
                .unwrap_or("Upstream error")
        });
    let json = match client {
        Claude if overflow => {
            json!({"type":"error","error":{"type":kind,"message":overflow::claude(message)}})
        }
        Claude => json!({"type":"error","error":{"type":kind,"message":message}}),
        Gemini => {
            json!({"error":{"code":response.status.as_u16(),"status":google,"message":message}})
        }
        _ => {
            let code = overflow.then_some(overflow::CODE);
            json!({"error":{"message":message,"type":kind,"param":null,"code":code}})
        }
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
