//! The sampling step a turn request names in its body's turn metadata
//! (0.180.0, `core/src/turn_metadata/sampling_lineage.rs`):
//! `sampling_request_id`, one UUID per step that retries keep, and
//! `predecessor_response_ids`, the response the step continues from. The
//! first step of a turn sends an empty list; an unknown source leaves the
//! list out. The CLI sends both to OpenAI's own hosts only
//! (`model-provider/src/provider.rs` `include_internal_metadata`) and never in
//! the `x-codex-turn-metadata` header, so a client pointed at this proxy
//! leaves them to the channel.

use super::identity::{self, Identity};
use futures_util::{StreamExt, stream};
use gproxy_protocol::{
    HttpBody,
    capability::StateWrite,
    codec::{SseDecoder, SseFrame},
    connection::{Bytes, WsFrame},
};
use gproxy_upstream::UpstreamState;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, PoisonError};

const METADATA: &str = "x-codex-turn-metadata";
const COMPLETED: &str = "response.completed";
/// The backend refuses a longer `client_metadata` value.
const MAX_METADATA_BYTES: usize = 8096;

/// Whether the CLI would send its internal metadata to this address.
pub(super) fn internal_host(uri: &http::Uri) -> bool {
    uri.scheme_str() == Some("https")
        && uri.host().is_some_and(|host| {
            matches!(
                host,
                "api.openai.com" | "chatgpt.com" | "chat.openai.com" | "chatgpt-staging.com"
            ) || host.ends_with(".chatgpt.com")
                || host.ends_with(".chatgpt-staging.com")
        })
}

fn response_key(thread_id: &str, turn_id: &str) -> String {
    format!("thread:{thread_id}:turn:{turn_id}:response")
}

/// `supported_response_id`: the id formats the CLI repeats.
fn supported(id: &str) -> bool {
    id.strip_prefix("resp_").is_some_and(|suffix| {
        matches!(suffix.len(), 32 | 48 | 50)
            && suffix
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// What `input` holds after the last prompt: model output or tool results of
/// this turn, and messages from other agents, whose responses are not known
/// here.
fn after_prompt(body: &Value) -> (bool, bool) {
    let Some(items) = body.get("input").and_then(Value::as_array) else {
        return (false, false);
    };
    let start = items
        .iter()
        .rposition(|item| identity::user_text(item).is_some())
        .map_or(0, |index| index + 1);
    let (mut continued, mut mail) = (false, false);
    for item in &items[start..] {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("message");
        continued |= kind == "reasoning"
            || kind.contains("call")
            || item.get("role").and_then(Value::as_str) == Some("assistant");
        mail |= kind == "agent_message";
    }
    (continued, mail)
}

/// Adds the step to the turn metadata of `body` and returns the state key its
/// response is remembered under. `None` when the body is not a turn or the
/// client named the step itself.
async fn annotate(
    state: &dyn UpstreamState,
    body: &mut Value,
    synthesized: bool,
) -> Option<String> {
    let slot = body.get("client_metadata")?.get(METADATA)?;
    let mut metadata = match slot {
        Value::String(text) => serde_json::from_str(text).ok()?,
        other => other.clone(),
    };
    let object = metadata.as_object_mut()?;
    let field = |name: &str| object.get(name).and_then(Value::as_str);
    if field("request_kind") != Some("turn") || object.contains_key("sampling_request_id") {
        return None;
    }
    let turn_id = field("turn_id")?.to_owned();
    let key = response_key(field("thread_id")?, &turn_id);

    let mut seed = Sha256::new();
    for name in ["previous_response_id", "input"] {
        if let Some(value) = body.get(name) {
            seed.update(value.to_string());
        }
    }
    let id = identity::derived_uuid(&format!(
        "codex-sampling:{turn_id}:{}",
        identity::hex(&seed.finalize())
    ));

    let last = state.get(&key).await.ok().flatten();
    let last = last
        .as_ref()
        .and_then(|entry| std::str::from_utf8(&entry.payload).ok());
    let predecessors = match (after_prompt(body), last) {
        ((_, true), _) => None,
        // A derived turn id repeats when a client asks the same prompt again.
        ((false, _), last) if synthesized || last.is_none() => Some(json!([])),
        (_, Some(id)) if supported(id) => Some(json!([id])),
        _ => None,
    };
    object.insert("sampling_request_id".into(), json!(id));
    if let Some(ids) = predecessors {
        object.insert("predecessor_response_ids".into(), ids);
    }
    let mut text = identity::ascii(&metadata.to_string());
    for name in ["predecessor_response_ids", "sampling_request_id"] {
        if text.len() <= MAX_METADATA_BYTES {
            break;
        }
        metadata.as_object_mut()?.remove(name);
        text = identity::ascii(&metadata.to_string());
    }
    body["client_metadata"][METADATA] = Value::String(text);
    Some(key)
}

/// The `client_metadata` of a synthesized turn (`responses_metadata.rs`
/// `client_metadata`). Values the client sent stay.
fn client_metadata(body: &mut Value, identity: &Identity, originator: &str) {
    let Some(turn) = identity::turn_metadata(identity) else {
        return;
    };
    let Some(body) = body.as_object_mut() else {
        return;
    };
    let slot = body.entry("client_metadata").or_insert(Value::Null);
    if slot.is_null() {
        *slot = json!({});
    }
    let Some(object) = slot.as_object_mut() else {
        return;
    };
    for (name, value) in [
        ("x-codex-installation-id", identity.installation_id.clone()),
        ("originator", originator.to_owned()),
        ("session_id", identity.session_id.clone()),
        ("thread_id", identity.thread_id.clone()),
        ("x-codex-window-id", identity.window_id()),
        ("turn_id", identity.turn_id.clone()),
        (METADATA, turn),
    ] {
        object.entry(name).or_insert(Value::String(value));
    }
}

/// Completes the metadata of an outgoing HTTP turn. Returns the state key for
/// `remember`.
pub(super) async fn request(
    state: &dyn UpstreamState,
    request: &mut http::Request<HttpBody>,
    identity: Option<&Identity>,
    originator: &str,
) -> Option<String> {
    let internal = internal_host(request.uri());
    if identity.is_none() && !internal {
        return None;
    }
    let HttpBody::Bytes(bytes) = request.body() else {
        return None;
    };
    let mut body: Value = serde_json::from_slice(bytes).ok()?;
    if let Some(identity) = identity {
        client_metadata(&mut body, identity, originator);
    }
    let key = if internal {
        annotate(state, &mut body, identity.is_some()).await
    } else {
        None
    };
    if identity.is_some() || key.is_some() {
        *request.body_mut() = HttpBody::Bytes(Bytes::from(body.to_string()));
    }
    key
}

/// The id of a completed response, from one event's JSON.
fn completed(data: &[u8]) -> Option<String> {
    if !data
        .windows(COMPLETED.len())
        .any(|window| window == COMPLETED.as_bytes())
    {
        return None;
    }
    let event: Value = serde_json::from_slice(data).ok()?;
    if event.get("type")?.as_str()? != COMPLETED {
        return None;
    }
    Some(event.pointer("/response/id")?.as_str()?.to_owned())
}

async fn store(state: &dyn UpstreamState, key: &str, id: String) {
    let Ok(entry) = state.get(key).await else {
        return;
    };
    let _ = state
        .compare_exchange(
            key,
            entry.map(|entry| entry.version),
            Some(StateWrite {
                payload: Bytes::from(id),
                expires_at: Some(super::request::expires_in(identity::TURN_STATE_TTL_MS)),
            }),
        )
        .await;
}

fn scan(decoder: &mut SseDecoder, bytes: &[u8]) -> Option<String> {
    decoder
        .push(bytes)
        .ok()?
        .into_iter()
        .find_map(|frame| match frame {
            SseFrame::Event(event) => completed(event.data.as_bytes()),
            SseFrame::Done => None,
        })
}

/// Remembers the response a stream completes, before the client sees it end.
pub(super) async fn remember(
    state: Arc<dyn UpstreamState>,
    key: String,
    body: HttpBody,
) -> HttpBody {
    let mut decoder = SseDecoder::new(crate::channel::UNBOUNDED);
    let upstream = match body {
        HttpBody::Stream(upstream) => upstream,
        HttpBody::Bytes(bytes) => {
            if let Some(id) = scan(&mut decoder, &bytes) {
                store(state.as_ref(), &key, id).await;
            }
            return HttpBody::Bytes(bytes);
        }
    };
    HttpBody::Stream(Box::pin(stream::unfold(
        (upstream, decoder, state, key),
        |(mut upstream, mut decoder, state, key)| async move {
            let chunk = upstream.next().await?;
            if let Ok(bytes) = &chunk
                && let Some(id) = scan(&mut decoder, bytes)
            {
                store(state.as_ref(), &key, id).await;
            }
            Some((chunk, (upstream, decoder, state, key)))
        },
    )))
}

/// The steps of one Responses WebSocket, which answers one request at a time.
#[derive(Clone)]
pub(super) struct Socket {
    state: Arc<dyn UpstreamState>,
    internal: bool,
    key: Arc<Mutex<Option<String>>>,
}

impl Socket {
    pub fn new(state: Arc<dyn UpstreamState>, uri: &http::Uri) -> Self {
        let https = uri.to_string().replacen("wss://", "https://", 1);
        Self {
            state,
            internal: https.parse().is_ok_and(|uri| internal_host(&uri)),
            key: Arc::default(),
        }
    }

    pub async fn outgoing(&self, frame: WsFrame) -> WsFrame {
        if !self.internal {
            return frame;
        }
        let bytes = match &frame {
            WsFrame::Text(text) => text.as_bytes(),
            WsFrame::Binary(bytes) => bytes.as_ref(),
            _ => return frame,
        };
        let Ok(mut body) = serde_json::from_slice::<Value>(bytes) else {
            return frame;
        };
        if body.get("type").and_then(Value::as_str) != Some("response.create") {
            return frame;
        }
        let key = match body.get_mut("response") {
            Some(response) if response.is_object() => {
                annotate(self.state.as_ref(), response, false).await
            }
            _ => annotate(self.state.as_ref(), &mut body, false).await,
        };
        let annotated = key.is_some();
        *self.key.lock().unwrap_or_else(PoisonError::into_inner) = key;
        match frame {
            WsFrame::Text(_) if annotated => WsFrame::Text(body.to_string()),
            WsFrame::Binary(_) if annotated => WsFrame::Binary(Bytes::from(body.to_string())),
            other => other,
        }
    }

    pub async fn incoming(&self, frame: &WsFrame) {
        if !self.internal {
            return;
        }
        let id = match frame {
            WsFrame::Text(text) => completed(text.as_bytes()),
            WsFrame::Binary(bytes) => completed(bytes),
            _ => None,
        };
        let Some(id) = id else {
            return;
        };
        let key = self
            .key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(key) = key {
            store(self.state.as_ref(), &key, id).await;
        }
    }
}
