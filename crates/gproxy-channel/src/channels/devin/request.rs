//! An OpenAI Chat Completions request rendered as `GetChatMessageRequest`.
//!
//! Field numbers are the ones the reference client puts on the wire; each is
//! named at its use site. Native tool definitions and history additionally
//! follow CLIProxyAPI devin_wire.go, verified with real CLI tool round trips.

use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::config::DevinConfig;
use super::models;
use super::proto::Message;
use gproxy_upstream::{CredentialView, UpstreamError};

// GetChatMessageRequest
const REQ_CLIENT_METADATA: u32 = 1;
const REQ_SYSTEM_PROMPT: u32 = 2;
const REQ_CHAT_MESSAGE: u32 = 3;
/// A constant 5 on every captured request; its meaning is not recorded.
const REQ_CONSTANT_SEVEN: u32 = 7;
const REQ_COMPLETION_CONFIG: u32 = 8;
const REQ_TOOL_CHOICE: u32 = 12;
/// A constant 1 on every captured request; its meaning is not recorded.
const REQ_CONSTANT_TWENTY: u32 = 20;
const REQ_MODEL_SELECTOR: u32 = 21;

// ClientMetadata
const META_CLIENT_NAME: u32 = 1;
const META_CLIENT_VERSION: u32 = 2;
const META_SESSION_TOKEN: u32 = 3;
const META_LOCALE: u32 = 4;
const META_OS: u32 = 5;
const META_VERSION_ECHO: u32 = 7;
const META_CLIENT_NAME_ECHO: u32 = 12;
const META_USER_JWT: u32 = 21;
const META_FINGERPRINT: u32 = 31;
/// The CLI's internal name again, on every call that names itself
/// `devin-cli` in #1 (captured 2026-11-28 and 2026-12-20).
const META_CLIENT_LABEL: u32 = 28;
/// Five packed varints on `GetCliModelConfigs` and `GetCliTeamSettings` only.
/// Devin CLI 3000.15.14 and 3000.17.20 both send exactly these values; the
/// binary embeds no descriptor, so the field's name and the meaning of the
/// values are not known.
const META_MODEL_LIST_VALUES: u32 = 30;
const MODEL_LIST_VALUES: &[u8] = &[3, 4, 6, 7, 8];

// ChatMessage
const MSG_UUID: u32 = 1;
const MSG_SOURCE: u32 = 2;
const MSG_TEXT: u32 = 3;
const MSG_IMAGES: u32 = 10;
const MSG_USER_PROMPT: u32 = 8;
const IMAGE_BASE64: u32 = 1;
const IMAGE_MIME: u32 = 2;

// CompletionConfig
const COMPLETION_ENABLED: u32 = 1;
const COMPLETION_MAX_TOKENS: u32 = 2;
/// `max_newlines`; see `config::DEFAULT_MAX_NEWLINES`.
const COMPLETION_MAX_NEWLINES: u32 = 3;
const COMPLETION_TEMPERATURE: u32 = 5;
const COMPLETION_TOP_K: u32 = 7;
const COMPLETION_TOP_P: u32 = 8;

/// `ChatMessage.source`. Only the values this channel emits are listed.
const SOURCE_USER: u64 = 1;
const SOURCE_ASSISTANT: u64 = 2;

/// The smallest temperature the upstream accepts: an exact 0 reliably answers
/// "an internal error occurred" while 0.001 succeeds (live finding recorded in
/// `devin-connect.js::buildCompletionConfig`). OpenAI clients routinely ask
/// for 0, so the request is clamped rather than failed.
const MIN_TEMPERATURE: f64 = 0.001;
const DEFAULT_TEMPERATURE: f64 = 1.0;
const DEFAULT_TOP_K: u64 = 40;
/// The CLI holds top_p as an f32 and widens it, so the default goes out as
/// 0.95f32, not 0.95 (`000000606666ee3f`, captured 2026-11-28).
const DEFAULT_TOP_P: f64 = 0.95_f32 as f64;

/// `ClientMetadata` #31: Devin CLI 3000.15.14 sends 430 hexadecimal characters
/// (215 bytes), a fresh value on every call (captured 2026-11-28). The
/// reference recorded 732 from an older build; a configured fingerprint of
/// that length is still sent as it is.
pub const FINGERPRINT_HEX_CHARS: usize = 430;
const LEGACY_FINGERPRINT_HEX_CHARS: usize = 732;

/// The session token and the client identity that travel with it.
pub(super) struct Auth<'a> {
    pub token: &'a str,
    /// This credential's device identity: stable, so sessions derived from it
    /// stay put. #31 itself is drawn fresh from it per call unless the
    /// credential configured one.
    pub fingerprint: String,
    pub configured_fingerprint: bool,
    pub user_jwt: Option<&'a str>,
}

/// Read the credential. The secret is `{"session_token": "..."}`, with
/// `api_key` accepted for manual credentials and `access_token` for saved OAuth logins,
/// plus an optional `fingerprint`, an optional `device_seed` and an optional
/// short-lived `user_jwt`.
pub(super) fn auth<'a>(credential: &CredentialView<'a>) -> Result<Auth<'a>, UpstreamError> {
    let token = ["session_token", "api_key", "token", "access_token"]
        .into_iter()
        .find_map(|key| credential.secret.get(key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or(UpstreamError::InvalidCredential)?;
    let configured = credential.secret.get("fingerprint").and_then(Value::as_str);
    let fingerprint = match configured {
        Some(configured) => validate_fingerprint(configured.trim())?.to_owned(),
        None => derive_fingerprint(&fingerprint_seed(credential)),
    };
    Ok(Auth {
        token,
        fingerprint,
        configured_fingerprint: configured.is_some(),
        user_jwt: credential
            .secret
            .get("user_jwt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|jwt| !jwt.is_empty()),
    })
}

/// The seed the device fingerprint is stretched from. **Never the session
/// token.** The reference derives its stable-device value from a separate
/// seed on purpose, and says why: the `info` label namespaces distinct
/// fingerprints from one seed *"so the #31 metadata and, later, the login UA
/// cannot be cross-correlated or reversed"* (`devin-connect.js`, the comment
/// above `deriveDeviceBytes`). Deriving #31 from the credential would make a
/// 366-byte value that is public-to-upstream a deterministic function of the
/// secret, and would make every deployment that pastes the same token present
/// the identical device — the opposite of what a device fingerprint is for.
///
/// The default seed is this credential's host identity, which is stable for
/// the credential's lifetime, needs nothing persisted beyond the row that
/// already exists, is not secret, and differs between two installations that
/// share one token. A credential may name its own `device_seed` instead, which
/// is what to set when a device identity has to survive re-adding the account.
fn fingerprint_seed(credential: &CredentialView<'_>) -> String {
    credential
        .secret
        .get("device_seed")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|seed| !seed.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}/{}", credential.provider_id, credential.id))
}

/// Reject a fingerprint the upstream would reject, here rather than there:
/// the server's complaint is an opaque "internal" error that looks like a
/// dead account.
pub fn validate_fingerprint(value: &str) -> Result<&str, UpstreamError> {
    if ![FINGERPRINT_HEX_CHARS, LEGACY_FINGERPRINT_HEX_CHARS].contains(&value.len())
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(UpstreamError::InvalidCredential);
    }
    Ok(value)
}

/// Stretch a seed into the 215 bytes #31 wants: SHA-256 in counter mode with
/// a label, which is the HKDF expand phase the reference uses (it reaches for
/// HMAC-SHA256; the label, not the construction, is what does the work here).
/// Same seed in, same fingerprint out, with nothing persisted; a different
/// seed gives an unrelated device. The upstream checks only the shape, so the
/// construction is this channel's own choice — see [`fingerprint_seed`] for
/// what must *not* be fed to it.
pub fn derive_fingerprint(seed: &str) -> String {
    let mut out = String::with_capacity(FINGERPRINT_HEX_CHARS);
    let mut previous = [0_u8; 32];
    let mut counter = 0_u8;
    while out.len() < FINGERPRINT_HEX_CHARS {
        counter = counter.wrapping_add(1);
        let mut hasher = Sha256::new();
        hasher.update(previous);
        hasher.update(seed.as_bytes());
        hasher.update(b"devin-clientmeta");
        hasher.update([counter]);
        previous = hasher.finalize().into();
        for byte in previous {
            if out.len() < FINGERPRINT_HEX_CHARS {
                out.push_str(&format!("{byte:02x}"));
            }
        }
    }
    out
}

/// A random version-4 UUID: the per-message and per-session identifiers the
/// upstream lets the client choose.
pub(super) fn uuid() -> Result<String, UpstreamError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        UpstreamError::Host(format!(
            "operating-system randomness is unavailable: {error}"
        ))
    })?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = |slice: &[u8]| {
        slice
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    Ok(format!(
        "{}-{}-{}-{}-{}",
        hex(&bytes[..4]),
        hex(&bytes[4..6]),
        hex(&bytes[6..8]),
        hex(&bytes[8..10]),
        hex(&bytes[10..])
    ))
}

/// One encoded request plus what the response translation needs to know.
pub(super) struct Prepared {
    /// The protobuf message, before it is wrapped in a Connect envelope.
    pub body: Vec<u8>,
    /// The name the client asked for, echoed back in the response.
    pub model: String,
    /// The output cap the caller set, if any. Truncation is inferred from it
    /// rather than from the upstream's stop enum; see `stream.rs`.
    pub max_tokens: Option<u64>,
    /// The caller's stop sequences. The wire has no field for them, so they
    /// are enforced locally on the way back out; see `stream.rs`.
    pub stop: Vec<String>,
}

struct Turn {
    source: u64,
    text: String,
    images: Vec<(String, String)>,
    calls: Vec<Value>,
    call_id: Option<String>,
    reasoning: super::reasoning::Reasoning,
}

pub(super) fn parse(body: &[u8]) -> Result<Value, UpstreamError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|error| super::bad_request(format!("devin request JSON: {error}")))?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(super::bad_request("devin request must be an object"))
    }
}

/// OpenAI's `stop`: a bare string or up to four strings. Anything else in the
/// array is dropped, which is `normalizeStop` in
/// `samples/windsurfapi/src/stop-sequences.js`.
fn stop_sequences(request: &Value) -> Vec<String> {
    match request.get("stop") {
        Some(Value::String(one)) if !one.is_empty() => vec![one.clone()],
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_str)
            .filter(|sequence| !sequence.is_empty())
            .take(4)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Which call the metadata rides on. The CLI names itself `devin-cli` in #1
/// and repeats `chisel` in #28 on both; the model list also carries #30
/// (captured 2026-11-28 and 2026-12-20, CLI 3000.15.14 and 3000.17.20).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Call {
    Chat,
    ModelList,
}

pub(super) fn client_metadata(
    config: &DevinConfig,
    auth: &Auth<'_>,
    call: Call,
) -> Result<Message, UpstreamError> {
    let fingerprint = if auth.configured_fingerprint {
        auth.fingerprint.clone()
    } else {
        derive_fingerprint(&format!("{}:{}", auth.fingerprint, uuid()?))
    };
    let mut metadata = Message::new();
    metadata
        .string(META_CLIENT_NAME, super::config::CHAT_CLIENT_NAME)
        .string(META_CLIENT_VERSION, &config.client_version)
        .string(META_SESSION_TOKEN, auth.token)
        .string(META_LOCALE, &config.locale)
        .string(META_OS, &config.os)
        .string(META_VERSION_ECHO, &config.client_version)
        .string(META_CLIENT_NAME_ECHO, &config.client_name);
    if let Some(jwt) = auth.user_jwt {
        metadata.string(META_USER_JWT, jwt);
    }
    metadata.string(META_CLIENT_LABEL, &config.client_name);
    if call == Call::ModelList {
        metadata.bytes(META_MODEL_LIST_VALUES, MODEL_LIST_VALUES);
    }
    metadata.string(META_FINGERPRINT, &fingerprint);
    Ok(metadata)
}

pub(super) fn build(
    request: &Value,
    config: &DevinConfig,
    auth: &Auth<'_>,
) -> Result<Prepared, UpstreamError> {
    let model = request
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .ok_or_else(|| super::bad_request("devin request has no model"))?;
    let selector = models::resolve_request(model, request, &config.models)?;

    let messages = request
        .get("messages")
        .and_then(Value::as_array)
        .filter(|messages| !messages.is_empty())
        .ok_or_else(|| super::bad_request("devin request has no messages"))?;

    let mut system = String::new();
    let mut turns: Vec<Turn> = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .trim();
        let mut images = Vec::new();
        let text = content_text(message.get("content"), &mut images);
        if role == "system" || role == "developer" {
            if !text.is_empty() {
                if !system.is_empty() {
                    system.push('\n');
                }
                system.push_str(&super::prompt::system(&text));
            }
            continue;
        }
        let reasoning = if role == "assistant" {
            super::reasoning::Reasoning::from_message(message)?
        } else {
            Default::default()
        };
        let calls: Vec<Value> = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let call_id = message
            .get("tool_call_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        // An assistant turn with no text is dropped, images or not. Two live
        // findings say so: the Kimi workaround records 10/10 empty retries for
        // empty assistant turns (`devin-connect.js`, the exclusion above its
        // source switch), and "empty assistant turns poison upstream into
        // repeating empty turns" (`devin-connect-openai.js`). The same
        // exclusion covers image-only assistant turns — the reference keeps
        // them out explicitly ("Image-only assistants retain the legacy
        // exclusion") because admitting one puts back exactly the text-empty
        // wire frame the exclusion exists to prevent.
        if role == "assistant" && text.trim().is_empty() && calls.is_empty() && reasoning.is_empty()
        {
            continue;
        }
        let source = if role == "assistant" {
            SOURCE_ASSISTANT
        } else if role == "tool" {
            4
        } else {
            SOURCE_USER
        };
        // The upstream request validator rejects a same-source run of length
        // three or more with `invalid_argument`; a run of two is tolerated —
        // the request decodes and begins processing (`devin-connect.js`, the
        // comment above its coalescing loop, verified by wire-shape
        // comparison). So merge only the turn that would make a run reach
        // three, and leave shorter runs alone: rewriting a conversation more
        // than the wire requires changes what the model is shown.
        //
        // Only text-only neighbours merge. A turn carrying images encodes to
        // a different wire shape and must stay its own message even if that
        // leaves a long run: losing an image is worse than an invalid_argument
        // the operator can see.
        let run = turns
            .iter()
            .rev()
            .take_while(|turn| turn.source == source)
            .count();
        let mergeable = reasoning.is_empty()
            && run >= 2
            && calls.is_empty()
            && call_id.is_none()
            && images.is_empty()
            && turns.last().is_some_and(|last| {
                last.reasoning.is_empty()
                    && last.images.is_empty()
                    && last.calls.is_empty()
                    && last.call_id.is_none()
                    && last.source == source
            });
        // Responses carries reasoning as a separate item beside the assistant
        // message/tool calls. Reunite it with that turn for Devin's signed history.
        let reasoning_only = source == SOURCE_ASSISTANT
            && text.is_empty()
            && calls.is_empty()
            && images.is_empty()
            && !reasoning.is_empty();
        if let Some(last) = turns.last_mut()
            && source == SOURCE_ASSISTANT
            && last.source == SOURCE_ASSISTANT
            && ((reasoning_only && last.reasoning.is_empty())
                || (reasoning.is_empty()
                    && !last.reasoning.is_empty()
                    && last.text.is_empty()
                    && last.calls.is_empty()
                    && last.images.is_empty()))
        {
            last.text.push_str(&text);
            last.calls.extend(calls);
            last.images.extend(images);
            if reasoning_only {
                last.reasoning = reasoning;
            }
            continue;
        }
        match turns.last_mut() {
            Some(last) if mergeable => {
                if !text.is_empty() {
                    if !last.text.is_empty() {
                        last.text.push_str("\n\n");
                    }
                    last.text.push_str(&text);
                }
            }
            _ => turns.push(Turn {
                source,
                text,
                images,
                calls,
                call_id,
                reasoning,
            }),
        }
    }
    if turns.is_empty() {
        return Err(super::bad_request("devin request has no usable content"));
    }

    let tool_choice = request.get("tool_choice");
    let tools: Vec<&Value> = if tool_choice.and_then(Value::as_str) == Some("none") {
        Vec::new()
    } else {
        request
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|tool| tool.get("function"))
            .chain(
                request
                    .get("functions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .collect()
    };
    // ChatToolChoice (#12): 1 = option name, 2 = tool name. Verified live
    // 2026-11-25: `required` and `function` + name force a call, `none` drops
    // the tools upstream, and unknown option names (including `any`) are
    // rejected. `auto` is the upstream default and is not written; `none`
    // already removes the tools above.
    let forced: Option<(&str, Option<&str>)> = if tools.is_empty() {
        None
    } else {
        match tool_choice {
            Some(Value::String(choice)) if choice == "required" => Some(("required", None)),
            Some(choice @ Value::Object(_)) => choice
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(|name| ("function", Some(name))),
            _ => None,
        }
    };
    if !tools.is_empty() && system.trim().is_empty() {
        system = "You are a helpful assistant.".into();
    }
    let max_tokens = request
        .get("max_tokens")
        .or_else(|| request.get("max_completion_tokens"))
        .and_then(Value::as_u64)
        .filter(|cap| *cap > 0);

    let metadata = client_metadata(config, auth, Call::Chat)?;

    let mut completion = Message::new();
    let temperature = request
        .get("temperature")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_TEMPERATURE)
        .max(MIN_TEMPERATURE);
    completion
        .varint(COMPLETION_ENABLED, 1)
        .varint(
            COMPLETION_MAX_TOKENS,
            max_tokens.unwrap_or(config.max_tokens),
        )
        .varint(COMPLETION_MAX_NEWLINES, config.max_newlines)
        .double(COMPLETION_TEMPERATURE, temperature)
        .varint(
            COMPLETION_TOP_K,
            request
                .get("top_k")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_TOP_K),
        )
        .double(
            COMPLETION_TOP_P,
            request
                .get("top_p")
                .and_then(Value::as_f64)
                .unwrap_or(DEFAULT_TOP_P),
        );

    let mut out = Message::new();
    out.message(REQ_CLIENT_METADATA, &metadata)
        .string(REQ_SYSTEM_PROMPT, &system);
    for turn in &turns {
        out.message(REQ_CHAT_MESSAGE, &chat_message(turn)?);
    }
    out.varint(REQ_CONSTANT_SEVEN, 5)
        .message(REQ_COMPLETION_CONFIG, &completion)
        .varint(REQ_CONSTANT_TWENTY, 1)
        .string(REQ_MODEL_SELECTOR, &selector);
    // Native ToolDef: CLIProxyAPI devin_wire.go, fields 1=name, 2=description, 3=JSON schema.
    for tool in tools {
        let name = tool
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| super::bad_request("devin tool has no name"))?;
        let mut definition = Message::new();
        definition
            .string(1, name)
            .string(
                2,
                &super::prompt::tool_description(
                    tool.get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ),
            )
            .string(
                3,
                &tool
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({"type":"object","properties":{}}))
                    .to_string(),
            );
        out.message(10, &definition);
    }
    if let Some((option, name)) = forced {
        let mut choice = Message::new();
        choice.string(1, option);
        if let Some(name) = name {
            choice.string(2, name);
        }
        out.message(REQ_TOOL_CHOICE, &choice);
    }
    // Session metadata is appended after validation by session::Session.

    Ok(Prepared {
        body: out.into_bytes(),
        model: model.to_owned(),
        max_tokens,
        stop: stop_sequences(request),
    })
}

fn chat_message(turn: &Turn) -> Result<Message, UpstreamError> {
    let mut message = Message::new();
    message
        .string(MSG_UUID, &uuid()?)
        .varint(MSG_SOURCE, turn.source)
        .string(MSG_TEXT, &turn.text);
    // The CLI marks the person's own prompt with #8 `{1: 1}`; context it
    // injects as user turns goes without (captured 2026-11-28).
    if turn.source == SOURCE_USER {
        let mut kind = Message::new();
        kind.varint(1, 1);
        message.message(MSG_USER_PROMPT, &kind);
    }
    if !turn.reasoning.text.is_empty() {
        message.string(11, &turn.reasoning.text);
    }
    if !turn.reasoning.signature.is_empty() {
        message.bytes(12, &turn.reasoning.signature);
        message.string(18, &turn.reasoning.signature_type);
    }
    for call in &turn.calls {
        let mut encoded = Message::new();
        encoded
            .string(
                1,
                call.get("id").and_then(Value::as_str).unwrap_or_default(),
            )
            .string(
                2,
                call.pointer("/function/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
            .string(
                3,
                call.pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
        message.message(6, &encoded);
    }
    if let Some(id) = &turn.call_id {
        message.string(7, id);
    }
    for (data, mime) in &turn.images {
        let mut image = Message::new();
        // #10.1 carries the base64 *text*, not the decoded bytes.
        image.string(IMAGE_BASE64, data).string(IMAGE_MIME, mime);
        message.message(MSG_IMAGES, &image);
    }
    Ok(message)
}

/// Flatten OpenAI content into the single string a `ChatMessage` carries,
/// collecting inline images as it goes. Remote image URLs are not fetched.
fn content_text(value: Option<&Value>, images: &mut Vec<(String, String)>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => {
            let mut parts = Vec::new();
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text" | "input_text") => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            parts.push(text.to_owned());
                        }
                    }
                    Some("image_url" | "input_image") => {
                        let url = block
                            .pointer("/image_url/url")
                            .or_else(|| block.get("image_url"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if let Some(image) = data_url(url) {
                            images.push(image);
                        }
                    }
                    _ => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            parts.push(text.to_owned());
                        }
                    }
                }
            }
            parts.join("\n")
        }
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// `data:image/png;base64,…` to the pair `ImageData` wants. The payload is
/// validated as base64 but kept in its text form, which is what #10.1 takes.
fn data_url(url: &str) -> Option<(String, String)> {
    let rest = url.trim().strip_prefix("data:")?;
    let (media, data) = rest.split_once(",")?;
    let media = media.strip_suffix(";base64")?;
    if !media.starts_with("image/") {
        return None;
    }
    let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&data)
        .ok()?;
    Some((data, media.to_owned()))
}
