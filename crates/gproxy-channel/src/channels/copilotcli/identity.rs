//! What the Copilot CLI announces about itself on a call to the Copilot origin.
//!
//! Captured from Copilot CLI 1.0.129. Every call names the machine, which is
//! derived from the credential, and the interaction. A generation adds the
//! session, the agent task, a request id and who is asking. The interaction
//! and the task last for one question: the CLI keeps them while it answers
//! its own tool calls and replaces them when a person writes again. Outside a
//! GitHub repository it names the repository `__no_repository__`.

use super::auth;
use super::config::{
    ACCEPT_ENCODING, CLI_USER_AGENT, CLI_VERSION, COPILOT_API_VERSION, EDITOR_VERSION, HARNESS_ID,
    INTEGRATION_ID, OPENAI_INTENT,
};
use crate::channel::ChannelHeaders;
use gproxy_upstream::{CredentialView, UpstreamError};
use http::{HeaderMap, HeaderName, HeaderValue, header};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// What the CLI itself sends. The channel sets every one of them, so a
/// provider allow-list can never hide the client being impersonated.
pub const CLI_HEADERS: ChannelHeaders = ChannelHeaders {
    names: &[
        "accept",
        "accept-encoding",
        "copilot-harness-id",
        "copilot-harness-version",
        "copilot-integration-id",
        "editor-version",
        "openai-intent",
        "user-agent",
        "x-agent-task-id",
        "x-client-machine-id",
        "x-client-session-id",
        "x-github-api-version",
        "x-github-repository-host",
        "x-github-repository-nwo",
        "x-initiator",
        "x-interaction-id",
        "x-interaction-type",
        "x-request-id",
    ],
    prefixes: &[],
};

/// Header names the channel owns; a client may not supply its own.
pub(super) const CHANNEL_HEADERS: &[&str] = CLI_HEADERS.names;

const NO_REPOSITORY: &str = "__no_repository__";

/// Where a generation stands in its conversation.
#[derive(Debug, Default, PartialEq, Eq)]
struct Turn {
    /// The last item is the agent's own: a tool result or an earlier answer.
    agent: bool,
    /// Messages a person has written so far.
    questions: usize,
    /// What stays the same for the whole conversation.
    conversation: Option<String>,
}

/// Chat Completions `messages`, or a Responses `input`, where an item without
/// a role (a function call, its output, reasoning) is the agent's.
fn turn(body: Option<&[u8]>) -> Turn {
    let Some(body) = body.and_then(|body| serde_json::from_slice::<Value>(body).ok()) else {
        return Turn::default();
    };
    let mut turn = Turn::default();
    let mut first = None;
    match body.get("messages").or_else(|| body.get("input")) {
        Some(Value::Array(items)) => {
            for item in items {
                match item.get("role").and_then(Value::as_str) {
                    Some("system" | "developer") => {}
                    Some("user") => {
                        turn.agent = false;
                        turn.questions += 1;
                        first = first.or(Some(item));
                    }
                    _ => turn.agent = true,
                }
            }
        }
        input => first = input,
    }
    turn.conversation = body
        .get("prompt_cache_key")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| first.map(Value::to_string));
    turn
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(&mut out, "{byte:02x}");
        out
    })
}

/// A version-4 UUID laid over the first sixteen bytes it is given.
fn uuid(source: impl AsRef<[u8]>) -> String {
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&source.as_ref()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{}-{}-{}-{}-{}",
        hex(&bytes[..4]),
        hex(&bytes[4..6]),
        hex(&bytes[6..8]),
        hex(&bytes[8..10]),
        hex(&bytes[10..])
    )
}

/// The machine this credential claims to be, derived from its GitHub token
/// so the same credential is always the same machine (v3
/// `identity.rs::machine_id`).
fn machine_id(github_token: &str) -> String {
    uuid(Sha256::digest(format!("copilot-machine:{github_token}")))
}

/// A fresh id.
fn random_id() -> Result<String, UpstreamError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        UpstreamError::Host(format!(
            "operating-system randomness is unavailable: {error}"
        ))
    })?;
    Ok(uuid(bytes))
}

/// The GitHub token as the bearer plus the CLI's identity, on a request whose
/// forwarded headers have already had the channel's own names dropped.
/// `generation` is None for the model list, and holds no body when it streams.
pub(super) fn apply(
    headers: &mut HeaderMap,
    credential: &CredentialView<'_>,
    generation: Option<Option<&[u8]>>,
) -> Result<(), UpstreamError> {
    let github_token = auth::github_token(credential)?;
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {github_token}"))
            .map_err(|_| UpstreamError::InvalidCredential)?,
    );
    for (name, value) in [
        ("accept", "*/*"),
        ("accept-encoding", ACCEPT_ENCODING),
        ("content-type", "application/json"),
        ("copilot-harness-id", HARNESS_ID),
        ("copilot-harness-version", CLI_VERSION),
        ("copilot-integration-id", INTEGRATION_ID),
        ("editor-version", EDITOR_VERSION),
        ("openai-intent", OPENAI_INTENT),
        ("user-agent", CLI_USER_AGENT),
        ("x-github-api-version", COPILOT_API_VERSION),
    ] {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    let mut put = |name: &'static str, value: String| {
        let value = HeaderValue::from_str(&value)
            .map_err(|_| UpstreamError::InvalidConfig(format!("header `{name}`")))?;
        headers.insert(HeaderName::from_static(name), value);
        Ok::<_, UpstreamError>(())
    };
    put("x-client-machine-id", machine_id(github_token))?;
    let Some(body) = generation else {
        put("x-initiator", "user".into())?;
        return put("x-interaction-id", random_id()?);
    };

    let turn = turn(body);
    let session = match &turn.conversation {
        Some(conversation) => uuid(Sha256::digest(format!(
            "copilot-session:{github_token}:{conversation}"
        ))),
        None => random_id()?,
    };
    let turn_id = |kind: &str| {
        let questions = turn.questions;
        uuid(Sha256::digest(format!(
            "copilot-{kind}:{session}:{questions}"
        )))
    };
    let initiator = if turn.agent { "agent" } else { "user" };
    put("x-initiator", initiator.into())?;
    put("x-interaction-type", format!("conversation-{initiator}"))?;
    put("x-interaction-id", turn_id("interaction"))?;
    put("x-agent-task-id", turn_id("task"))?;
    put("x-client-session-id", session)?;
    put("x-github-repository-host", NO_REPOSITORY.into())?;
    put("x-github-repository-nwo", NO_REPOSITORY.into())?;
    put("x-request-id", random_id()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_message_says_who_is_asking() {
        let at = |body: &[u8]| {
            let turn = turn(Some(body));
            (turn.agent, turn.questions)
        };
        let user = br#"{"messages":[{"role":"user","content":"hi"}]}"#;
        assert_eq!(at(user), (false, 1));
        let tool = br#"{"messages":[{"role":"user","content":"hi"},{"role":"assistant"},{"role":"tool","content":"result"}]}"#;
        assert_eq!(at(tool), (true, 1));
        let again = br#"{"messages":[{"role":"user","content":"hi"},{"role":"assistant","content":"yes"},{"role":"user","content":"more"}]}"#;
        assert_eq!(at(again), (false, 2));
        let output = br#"{"input":[{"role":"user","content":"hi"},{"type":"function_call"},{"type":"function_call_output"}]}"#;
        assert_eq!(at(output), (true, 1));
        assert_eq!(at(br#"{"input":"hi"}"#), (false, 0));
        // A streamed request body is never parsed, so it is a person asking.
        assert_eq!(turn(None), Turn::default());
        assert_eq!(turn(Some(b"not json")), Turn::default());
    }

    #[test]
    fn the_two_ids_are_uuids_and_only_one_of_them_moves() {
        let id = random_id().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'4');
        assert!(matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        assert_ne!(id, random_id().unwrap());
        assert_eq!(machine_id("github"), machine_id("github"));
        assert_ne!(machine_id("github"), machine_id("other"));
    }
}
