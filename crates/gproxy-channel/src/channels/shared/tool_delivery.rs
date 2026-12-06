//! Magic tool delivery strings, for the channels whose native dialect is
//! Gemini.
//!
//! A client embeds one of three tokens in any text of a `generateContent` or
//! `streamGenerateContent` body:
//!
//! - the tool token asks for the reply to be delivered through a function
//!   call. The request gains one function, `narrative`, with a single `text`
//!   argument, and `toolConfig` forces the model to call it. In the response
//!   the call is turned back into a text part, so the client reads an
//!   ordinary reply and its history never holds a function call.
//! - the wrap begin and wrap end tokens do the same and also move every text
//!   between them out of `systemInstruction` and `contents` into the
//!   function's description, one `<message role="...">` section per message
//!   in request order. A begin token without an end token wraps to the end
//!   of the request. Text outside the pair, and every part that is not plain
//!   text, stays where it was. When no user turn is left outside, one short
//!   user turn pointing at the function is added, because Gemini refuses a
//!   request without contents.
//!
//! The tokens are always stripped. Nothing else changes when the provider
//! has not enabled the feature or when the client declares tools of its own,
//! and a body without a token is forwarded byte for byte.
//!
//! Gemini sends a function call's arguments whole, so a streamed reply
//! arrives as one text part once the model has finished writing it.

#[cfg(any(feature = "aistudio", feature = "vertex", feature = "vertexexpress"))]
use crate::channel::{BaseChannel, OperationContext, PrepareContext};
use crate::channel::{UNBOUNDED, read_body};
use futures_util::{StreamExt, stream};
use gproxy_protocol::codec::{SseDecoder, SseEncoder, SseEvent, SseFrame};
use gproxy_protocol::connection::{ByteStream, Bytes, TransportError};
use gproxy_protocol::{Dialect, HttpBody, Operation, OperationKey, WireResponse};
use gproxy_upstream::{ConfigKey, ConfigKeyKind, ProviderView, UpstreamError};
use http::header;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;

/// Provider `config` key that turns the feature on.
const CONFIG_KEY: &str = "enable_gemini_magic_tool_delivery";
const CONFIG_KEY_HELP: &str = "Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way.";

/// Common prefix of the three tokens; a body without it needs no parsing.
const MAGIC_PREFIX: &str = "GPROXY_MAGIC_STRING_TRIGGER_TOOL_";
const MAGIC_TOOL: &str = "GPROXY_MAGIC_STRING_TRIGGER_TOOL_DELIVERY_5JY1C1F45GL7EQGEFG7V4N684PMA5K1TZKJN3SCTHPH0DFANW1UVULN854P94LAW";
const MAGIC_WRAP_BEGIN: &str = "GPROXY_MAGIC_STRING_TRIGGER_TOOL_WRAP_BEGIN_KUT5IZMSFP80VXGOX8SU4YLG55XV8YDRFZH4L4UO06VU8OQ2FNDNCH62CKSIWUBV";
const MAGIC_WRAP_END: &str = "GPROXY_MAGIC_STRING_TRIGGER_TOOL_WRAP_END_BYZIK9PA49IR99W6XJ6GXMQ044WYGX35ZRHDYLLJMVOG7G3RO6QKGTBCHCYKSQB2";
const MAGIC: &[&str] = &[MAGIC_TOOL, MAGIC_WRAP_BEGIN, MAGIC_WRAP_END];

/// The delivery function, as effect-tavern's `deliver: "tool"` declares it.
const TOOL_NAME: &str = "narrative";
const TOOL_DESCRIPTION: &str = "Deliver the complete scene narration.";
const PARAM_DESCRIPTION: &str = "The full reply, nothing omitted.";
/// The user turn added when wrapping leaves none outside the description.
const WRAP_TURN: &str = "Read the narrative tool's description, then call it with your reply.";

/// The provider config key, for a channel descriptor.
pub(crate) fn config_key() -> ConfigKey {
    ConfigKey::optional(CONFIG_KEY, ConfigKeyKind::Bool, CONFIG_KEY_HELP)
}

/// Whether the provider enables magic tool delivery.
pub(crate) fn enabled(provider: ProviderView<'_>) -> bool {
    provider
        .config
        .get(CONFIG_KEY)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Shape a request body. Returns the body to send and whether its response
/// has to go through [`restore`].
pub(crate) fn shape(body: HttpBody, key: OperationKey, enabled: bool) -> (HttpBody, bool) {
    let generation = matches!(
        key.operation,
        Operation::GenerateContent | Operation::StreamGenerateContent
    );
    let HttpBody::Bytes(bytes) = body else {
        return (body, false);
    };
    if key.dialect != Dialect::Gemini || !generation || !contains_token(&bytes) {
        return (HttpBody::Bytes(bytes), false);
    }
    let Some(mut value) = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object)
    else {
        return (HttpBody::Bytes(bytes), false);
    };
    let delivered = apply(&mut value, enabled);
    (HttpBody::Bytes(Bytes::from(value.to_string())), delivered)
}

/// Turn the delivery call in a successful response back into text. An SSE
/// body is rewritten event by event; anything else is buffered and rewritten
/// as one JSON document.
pub(crate) async fn restore(
    mut response: WireResponse<HttpBody>,
) -> Result<WireResponse<HttpBody>, UpstreamError> {
    if !response.status.is_success() {
        return Ok(response);
    }
    response.headers.remove(header::CONTENT_LENGTH);
    let sse = response
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/event-stream"));
    if sse {
        response.body = restore_sse(response.body);
        return Ok(response);
    }
    let bytes = read_body(response.body).await?;
    response.body = HttpBody::Bytes(match serde_json::from_slice::<Value>(&bytes) {
        Ok(mut value) => {
            restore_value(&mut value);
            Bytes::from(value.to_string())
        }
        Err(_) => bytes,
    });
    Ok(response)
}

/// The default single HTTP exchange of a channel, with the request shaped
/// before `prepare` and the response restored after it. For channels whose
/// generation otherwise goes through `prepare` alone.
#[cfg(any(feature = "aistudio", feature = "vertex", feature = "vertexexpress"))]
pub(crate) async fn http(
    channel: &(impl BaseChannel + ?Sized),
    operation: Operation,
    context: OperationContext<'_>,
) -> Result<WireResponse<HttpBody>, UpstreamError> {
    let key = OperationKey {
        operation,
        dialect: context.dialect,
    };
    let mut request = context.request;
    let (body, delivered) = shape(request.body, key, enabled(context.provider));
    request.body = body;
    let prepared = channel.prepare(PrepareContext {
        provider: context.provider,
        credential: context.credential,
        operation: key,
        request,
        endpoint_override: context.endpoint_override,
    })?;
    let response = context.client.send(prepared).await?;
    if delivered {
        restore(response).await
    } else {
        Ok(response)
    }
}

fn contains_token(bytes: &[u8]) -> bool {
    let prefix = MAGIC_PREFIX.as_bytes();
    bytes.len() >= prefix.len() && bytes.windows(prefix.len()).any(|window| window == prefix)
}

/// Remove every token from every string in `value`.
fn strip_tokens(value: &mut Value) {
    match value {
        Value::String(text) => {
            for token in MAGIC {
                if text.contains(token) {
                    *text = text.replace(token, "");
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(strip_tokens),
        Value::Object(map) => map.values_mut().for_each(strip_tokens),
        _ => {}
    }
}

/// Strip the tokens and, when delivery applies, wrap and declare the
/// function. Returns whether the function was declared.
fn apply(body: &mut Value, enabled: bool) -> bool {
    let text = body.to_string();
    let requested = text.contains(MAGIC_TOOL) || text.contains(MAGIC_WRAP_BEGIN);
    let own_tools = body
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| !tools.is_empty());
    if !enabled || !requested || own_tools {
        strip_tokens(body);
        return false;
    }
    let context = wrap(body);
    strip_tokens(body);
    let description = if context.is_empty() {
        TOOL_DESCRIPTION.to_owned()
    } else {
        format!("{TOOL_DESCRIPTION}\n\n{context}")
    };
    let Some(map) = body.as_object_mut() else {
        return false;
    };
    map.remove("tool_config");
    map.insert(
        "tools".into(),
        json!([{ "functionDeclarations": [{
            "name": TOOL_NAME,
            "description": description,
            "parameters": {
                "type": "OBJECT",
                "properties": { "text": { "type": "STRING", "description": PARAM_DESCRIPTION } },
                "required": ["text"],
            },
        }] }]),
    );
    map.insert(
        "toolConfig".into(),
        json!({ "functionCallingConfig": {
            "mode": "ANY",
            "allowedFunctionNames": [TOOL_NAME],
        } }),
    );
    true
}

/// Move the text between the wrap tokens out of the system instruction and
/// the contents, in request order. Returns the sections for the description;
/// empty when the body holds no wrap begin token.
fn wrap(body: &mut Value) -> String {
    let Some(map) = body.as_object_mut() else {
        return String::new();
    };
    let mut inside = false;
    let mut sections = Vec::new();
    for name in ["systemInstruction", "system_instruction"] {
        let emptied = map
            .get_mut(name)
            .is_some_and(|system| wrap_message(system, "system", &mut inside, &mut sections));
        if emptied {
            map.remove(name);
        }
    }
    if let Some(contents) = map.get_mut("contents").and_then(Value::as_array_mut) {
        contents.retain_mut(|content| {
            let role = content
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("user")
                .to_owned();
            !wrap_message(content, &role, &mut inside, &mut sections)
        });
        let user_turn = contents
            .iter()
            .any(|content| content.get("role").and_then(Value::as_str) != Some("model"));
        if !sections.is_empty() && !user_turn {
            contents.push(json!({ "role": "user", "parts": [{ "text": WRAP_TURN }] }));
        }
    }
    sections.join("\n\n")
}

/// Wrap one message's text parts. The wrapped text becomes one section; a
/// part left without text is dropped, as is a thought inside the pair.
/// Returns whether the message has no parts left.
fn wrap_message(
    message: &mut Value,
    role: &str,
    inside: &mut bool,
    sections: &mut Vec<String>,
) -> bool {
    let Some(parts) = message.get_mut("parts").and_then(Value::as_array_mut) else {
        return false;
    };
    let before = parts.len();
    let mut wrapped = String::new();
    parts.retain_mut(|part| {
        let thought = part.get("thought").and_then(Value::as_bool) == Some(true);
        let Some(Value::String(text)) = part.get_mut("text") else {
            return true;
        };
        let started_inside = *inside;
        let moved = split(text, inside);
        if !started_inside && !*inside && moved.is_empty() {
            return true;
        }
        if !thought {
            wrapped.push_str(&moved);
        }
        !text.is_empty()
    });
    if !wrapped.is_empty() {
        sections.push(format!("<message role=\"{role}\">\n{wrapped}\n</message>"));
    }
    before > 0 && parts.is_empty()
}

/// Cut `text` at the wrap tokens: what lies outside the pair stays in `text`,
/// what lies inside is returned. `inside` carries the state across texts.
fn split(text: &mut String, inside: &mut bool) -> String {
    let mut outside = String::new();
    let mut moved = String::new();
    let mut rest = text.as_str();
    loop {
        let token = if *inside {
            MAGIC_WRAP_END
        } else {
            MAGIC_WRAP_BEGIN
        };
        let (head, tail) = match rest.find(token) {
            Some(at) => (&rest[..at], Some(&rest[at + token.len()..])),
            None => (rest, None),
        };
        if *inside {
            moved.push_str(head);
        } else {
            outside.push_str(head);
        }
        match tail {
            Some(tail) => {
                *inside = !*inside;
                rest = tail;
            }
            None => break,
        }
    }
    *text = outside;
    moved
}

/// Rewrite one response document: a `GenerateContentResponse`, or the array
/// of them a stream without `alt=sse` returns.
fn restore_value(value: &mut Value) {
    if let Value::Array(chunks) = value {
        chunks.iter_mut().for_each(restore_value);
        return;
    }
    let Some(candidates) = value.get_mut("candidates").and_then(Value::as_array_mut) else {
        return;
    };
    for candidate in candidates {
        let Some(parts) = candidate
            .pointer_mut("/content/parts")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for part in parts {
            restore_part(part);
        }
    }
}

/// A call of the delivery function becomes a text part holding its `text`
/// argument; every other key of the part, `thoughtSignature` included, stays.
fn restore_part(part: &mut Value) {
    let Some(map) = part.as_object_mut() else {
        return;
    };
    let delivery = map
        .get("functionCall")
        .and_then(|call| call.get("name"))
        .and_then(Value::as_str)
        == Some(TOOL_NAME);
    if !delivery {
        return;
    }
    let text = map
        .remove("functionCall")
        .and_then(|mut call| call.get_mut("args").map(Value::take))
        .map(|args| match args.get("text") {
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let mut restored = Map::new();
    restored.insert("text".into(), Value::String(text));
    restored.append(map);
    *map = restored;
}

struct Codec {
    decoder: SseDecoder,
    encoder: SseEncoder,
}

impl Codec {
    fn emit(&mut self, frames: Vec<SseFrame>) -> Result<Vec<Bytes>, UpstreamError> {
        let invalid = |error: gproxy_protocol::codec::CodecError| {
            UpstreamError::InvalidResponse(error.to_string())
        };
        let mut output = Vec::with_capacity(frames.len());
        for frame in frames {
            let bytes = match frame {
                SseFrame::Done => self.encoder.done(),
                SseFrame::Event(event) => {
                    let data = match serde_json::from_str::<Value>(&event.data) {
                        Ok(mut value) => {
                            restore_value(&mut value);
                            value.to_string()
                        }
                        Err(_) => event.data.clone(),
                    };
                    self.encoder.event(&SseEvent { data, ..event })
                }
            }
            .map_err(invalid)?;
            output.push(bytes);
        }
        Ok(output)
    }
}

/// Re-emit an SSE body with every payload restored. A buffered body is
/// treated as a single chunk.
fn restore_sse(body: HttpBody) -> HttpBody {
    let upstream: ByteStream = match body {
        HttpBody::Stream(stream) => stream,
        HttpBody::Bytes(bytes) => Box::pin(stream::once(async move { Ok(bytes) })),
    };
    let codec = Codec {
        decoder: SseDecoder::new(UNBOUNDED),
        encoder: SseEncoder::new(UNBOUNDED),
    };
    let state = (
        upstream,
        codec,
        VecDeque::<Result<Bytes, TransportError>>::new(),
        false,
    );
    HttpBody::Stream(Box::pin(stream::unfold(
        state,
        |(mut upstream, mut codec, mut queue, mut ended)| async move {
            loop {
                if let Some(next) = queue.pop_front() {
                    return Some((next, (upstream, codec, queue, ended)));
                }
                if ended {
                    return None;
                }
                let frames = match upstream.next().await {
                    Some(Ok(bytes)) => codec.decoder.push(&bytes),
                    Some(Err(error)) => {
                        ended = true;
                        queue.push_back(Err(error));
                        continue;
                    }
                    None => {
                        ended = true;
                        codec.decoder.finish()
                    }
                };
                let result = frames
                    .map_err(|error| UpstreamError::InvalidResponse(error.to_string()))
                    .and_then(|frames| codec.emit(frames));
                match result {
                    Ok(bytes) => queue.extend(bytes.into_iter().map(Ok)),
                    Err(error) => {
                        ended = true;
                        queue.push_back(Err(Box::new(error)));
                    }
                }
            }
        },
    )))
}
