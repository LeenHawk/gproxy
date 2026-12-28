//! What the CLI adds to a Messages call only when it talks to
//! `api.anthropic.com` itself. A CLI pointed at this proxy leaves it out, as
//! does any other client, although the channel does send to that host, so it
//! is completed here (2.1.358 captures with and without
//! `ANTHROPIC_BASE_URL`): the first-party betas, the request class, prompt id,
//! used tools and request id headers, and `diagnostics.previous_message_id`.
//!
//! `x-claude-code-prev-tool-durations` is not added: only the client knows
//! how long its tools ran.

use super::hygiene;
use futures_util::{StreamExt, stream};
use gproxy_protocol::{HttpBody, connection::Bytes};
use gproxy_upstream::{UpstreamError, UpstreamState};
use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const PROMPT_CACHING_SCOPE: &str = "prompt-caching-scope-2026-01-05";
const MID_CONVERSATION_TOOLS: &str = "mid-conversation-tool-changes-2026-07-01";
const CACHE_DIAGNOSIS: &str = "cache-diagnosis-2026-04-07";
/// The order of the betas from the per-turn ones on.
const BETA_ORDER: &[&str] = &[
    "per-turn-control-2026-07-01",
    MID_CONVERSATION_TOOLS,
    "tool-provenance-2026-10-26",
    "thinking-token-count-2026-05-13",
    "mid-conversation-system-clear-at-2026-08-21",
    "claude-code-side-query-2026-09-29",
    "effort-2025-11-24",
    "structured-outputs-2025-12-15",
    "dangerous-tool-use-2026-09-03",
    "thinking-binding-controls-2026-08-01",
    "thinking-display-updates-2026-08-18",
    "afk-mode-2026-01-31",
    "extended-cache-ttl-2025-04-11",
    CACHE_DIAGNOSIS,
];
/// The limits of the used-tools header (2.1.318 `Dy`).
const MAX_TOOLS: usize = 64;
const MAX_TOOLS_BYTES: usize = 7168;
/// The message id is in the first event of a stream.
const MAX_SCAN_BYTES: usize = 64 * 1024;

/// Who made the call, read from the body as the client sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Caller {
    /// A client that is not the CLI: no billing block. Its every call is a
    /// main-loop turn.
    Plain,
    /// A CLI in gateway mode, whose billing block has neither a checksum nor
    /// turn fields.
    Main,
    /// Such a CLI's side call, a session title for instance.
    Side,
    /// The CLI's quota probe at startup, which has no system prompt at all.
    Probe,
    /// A gateway-mode CLI's subagent. The request class of one was never captured.
    Subagent,
}

impl Caller {
    pub fn is_turn(self) -> bool {
        matches!(self, Self::Plain | Self::Main)
    }
}

/// `None` for a body that already has the first-party fields, and for one
/// that must be replayed as it is.
pub(super) fn caller(body: &Value, headers: &HeaderMap) -> Option<Caller> {
    let set = |name: &str| body.get(name).is_some_and(|value| !value.is_null());
    if set("thread") || set("fallback_credit_token") {
        return None;
    }
    let Some(billing) = hygiene::billing_text(body) else {
        let cli = headers
            .get(http::header::USER_AGENT)
            .is_some_and(|agent| agent.as_bytes().starts_with(b"claude-cli/"));
        return Some(if cli && !set("system") && !set("tools") {
            Caller::Probe
        } else {
            Caller::Plain
        });
    };
    if ["cch=", "cc_prompt_id=", "cc_turn_origin=", "cc_turn_index="]
        .iter()
        .any(|field| billing.contains(field))
    {
        return None;
    }
    if billing.contains("cc_is_subagent=true") {
        return Some(Caller::Subagent);
    }
    // The main loop thinks, manages its context or caches its messages; the
    // side calls do none of these.
    let cached = || {
        body.get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|message| message.get("content")?.as_array())
            .flatten()
            .any(|block| block.get("cache_control").is_some_and(|c| !c.is_null()))
    };
    Some(if set("thinking") || set("context_management") || cached() {
        Caller::Main
    } else {
        Caller::Side
    })
}

/// Whether a call belongs to a turn, so that the next one follows it.
pub(super) fn is_turn(body: &HttpBody, headers: &HeaderMap) -> bool {
    let HttpBody::Bytes(bytes) = body else {
        return true;
    };
    let Some(body) = hygiene::json_object(bytes) else {
        return true;
    };
    match caller(&body, headers) {
        Some(caller) => caller.is_turn(),
        None => hygiene::billing_text(&body).is_none_or(|text| {
            ["cc_prompt_id=", "cc_turn_origin=", "cc_turn_index="]
                .iter()
                .any(|field| text.contains(field))
        }),
    }
}

/// Whether the CLI treats this address as first-party.
pub(super) fn is_host(uri: &str) -> bool {
    uri.parse::<http::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https") && uri.host() == Some("api.anthropic.com")
    })
}

fn insert_beta(values: &mut Vec<String>, beta: &str) {
    if values.iter().any(|value| value == beta) {
        return;
    }
    let rank = |beta: &str| BETA_ORDER.iter().position(|known| *known == beta);
    let at = if beta == PROMPT_CACHING_SCOPE {
        values
            .iter()
            .position(|value| value.starts_with("context-management-"))
            .map(|index| index + 1)
    } else {
        values
            .iter()
            .position(|value| rank(value).is_some_and(|other| Some(other) > rank(beta)))
    };
    values.insert(at.unwrap_or(values.len()), beta.to_owned());
}

fn betas(body: &Value, headers: &mut HeaderMap, caller: Caller) {
    let mut values = hygiene::beta_values(headers);
    insert_beta(&mut values, PROMPT_CACHING_SCOPE);
    if caller == Caller::Probe {
        return hygiene::write_beta(headers, values);
    }
    insert_beta(&mut values, "tool-provenance-2026-10-26");
    // Sent for the models that also take tool changes mid-conversation.
    if values.iter().any(|value| value == MID_CONVERSATION_TOOLS) {
        insert_beta(&mut values, "mid-conversation-system-clear-at-2026-08-21");
    }
    if caller == Caller::Side {
        insert_beta(&mut values, "claude-code-side-query-2026-09-29");
    }
    if body.pointer("/output_config/effort").is_some_and(|v| !v.is_null()) {
        insert_beta(&mut values, "effort-2025-11-24");
    }
    if caller != Caller::Side && body.get("thinking").is_some_and(|v| !v.is_null()) {
        insert_beta(&mut values, "thinking-binding-controls-2026-08-01");
    }
    insert_beta(&mut values, CACHE_DIAGNOSIS);
    hygiene::write_beta(headers, values);
}

/// The tools the conversation has used, in order of first use.
fn used_tools(body: &Value) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for block in body
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|message| message.get("content")?.as_array())
        .flatten()
    {
        if block.get("type").and_then(Value::as_str) == Some("tool_use")
            && let Some(name) = block.get("name").and_then(Value::as_str)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    let tools: Vec<Value> = names.iter().map(|name| json!({"name": name})).collect();
    let text = Value::Array(tools).to_string();
    // Past its limits the CLI marks the list as cut in a way not captured.
    (names.len() <= MAX_TOOLS && text.len() <= MAX_TOOLS_BYTES).then_some(text)
}

fn random_uuid() -> Result<String, UpstreamError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        UpstreamError::Host(format!(
            "operating-system randomness is unavailable: {error}"
        ))
    })?;
    Ok(super::uuid_v4(bytes))
}

/// Completes a shaped Messages call. `previous` is the conversation's last
/// message id, or `None` when the host cannot track it.
pub(super) fn complete(
    body: &mut Value,
    headers: &mut HeaderMap,
    caller: Option<Caller>,
    previous: Option<Option<&str>>,
) -> Result<(), UpstreamError> {
    let put = |headers: &mut HeaderMap, name: &'static str, value: &str| {
        let name = HeaderName::from_static(name);
        if !headers.contains_key(&name)
            && let Ok(value) = HeaderValue::from_str(value)
        {
            headers.insert(name, value);
        }
    };
    put(headers, "x-client-request-id", &random_uuid()?);
    let Some(caller) = caller else {
        return Ok(());
    };
    betas(body, headers, caller);
    if let Some(tools) = used_tools(body) {
        put(headers, "x-claude-code-sandy-plover", &tools);
    }
    match caller {
        Caller::Side | Caller::Probe => {
            headers.insert(
                "x-claude-1p-request-class",
                HeaderValue::from_static("summary-extraction"),
            );
            headers.insert(
                "x-claude-code-request-class",
                HeaderValue::from_static("auxiliary"),
            );
        }
        Caller::Subagent => {
            headers.remove("x-claude-1p-request-class");
            headers.remove("x-claude-code-request-class");
        }
        Caller::Plain | Caller::Main => {
            if let Some(prompt) = hygiene::prompt_id(body) {
                put(headers, "x-claude-code-prompt-id", prompt);
            }
            if let Some(previous) = previous
                && let Some(root) = body.as_object_mut()
            {
                root.entry("diagnostics")
                    .or_insert_with(|| json!({"previous_message_id": previous}));
            }
        }
    }
    Ok(())
}

/// Where a conversation's last message id lives in channel state. A session
/// holds several conversations (subagents, or every client without a session
/// id of its own), told apart by their first prompt.
pub(super) fn message_key(session: &str, body: &HttpBody, headers: &HeaderMap) -> Option<String> {
    let HttpBody::Bytes(bytes) = body else {
        return None;
    };
    let body = hygiene::json_object(bytes)?;
    if !caller(&body, headers)?.is_turn() {
        return None;
    }
    let digest = Sha256::digest(hygiene::first_user_text(&body));
    Some(format!(
        "session:{session}:conversation:{}:prev_msg",
        super::hex(&digest[..8])
    ))
}

/// The first complete message id in `bytes`.
fn message_id(bytes: &[u8]) -> Option<String> {
    const PREFIX: &[u8] = b"\"msg_";
    let start = bytes.windows(PREFIX.len()).position(|w| w == PREFIX)? + 1;
    let end = start + bytes[start..].iter().position(|byte| *byte == b'"')?;
    let id = std::str::from_utf8(&bytes[start..end]).ok()?;
    hygiene::is_message_id(id).then(|| id.to_owned())
}

/// Remembers the message id of a response as it passes.
pub(super) async fn remember(
    state: Arc<dyn UpstreamState>,
    key: String,
    body: HttpBody,
) -> HttpBody {
    let upstream = match body {
        HttpBody::Stream(upstream) => upstream,
        HttpBody::Bytes(bytes) => {
            if let Some(id) = message_id(&bytes) {
                super::store(state.as_ref(), &key, id).await;
            }
            return HttpBody::Bytes(bytes);
        }
    };
    let pending = Some((Vec::<u8>::new(), state, key));
    HttpBody::Stream(Box::pin(stream::unfold(
        (upstream, pending),
        |(mut upstream, mut pending)| async move {
            let chunk: Result<Bytes, _> = upstream.next().await?;
            if let Ok(bytes) = &chunk
                && let Some((mut seen, state, key)) = pending.take()
            {
                seen.extend_from_slice(bytes);
                if let Some(id) = message_id(&seen) {
                    super::store(state.as_ref(), &key, id).await;
                } else if seen.len() < MAX_SCAN_BYTES {
                    pending = Some((seen, state, key));
                }
            }
            Some((chunk, (upstream, pending)))
        },
    )))
}
