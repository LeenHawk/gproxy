//! The few fields that decide about admission. Everything else is skipped.
//! A repeated field is an error, so both ends agree on what was authorized.
use crate::{
    Error, StateError,
    engine::execution::new_id,
    protocol::{Dialect, Operation},
    resource,
    transport::{Close, Frame, Message},
};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;
use std::borrow::Cow;

#[derive(Default, Deserialize)]
pub(in crate::engine) struct Client<'a> {
    #[serde(rename = "type", borrow, default)]
    pub kind: Cow<'a, str>,
    pub stream_id: Option<String>,
    pub event_id: Option<String>,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub previous_response_id: Option<String>,
    pub response_id: Option<String>,
    pub generate: Option<bool>,
    pub response: Option<Model>,
    pub setup: Option<Model>,
    pub session: Option<Session>,
    #[serde(alias = "clientContent")]
    client_content: Option<Content>,
    #[serde(alias = "realtimeInput")]
    realtime_input: Option<RealtimeInput>,
}

#[derive(Deserialize)]
pub(in crate::engine) struct Model {
    pub model: Option<String>,
}

#[derive(Default, Deserialize)]
pub(in crate::engine) struct Session {
    pub id: Option<String>,
    pub model: Option<String>,
    audio: Option<Audio>,
    input_audio_transcription: Option<Model>,
    delegation: Option<Delegation>,
}

#[derive(Deserialize)]
struct Audio {
    input: Option<AudioInput>,
}

#[derive(Deserialize)]
struct AudioInput {
    transcription: Option<Model>,
}

#[derive(Deserialize)]
struct Delegation {
    responses: Option<Model>,
    decisions: Option<Model>,
}

/// Models that a session uses besides its own.
#[derive(Default, Clone)]
pub(super) struct Helpers {
    pub transcription: Option<String>,
    pub responses: Option<String>,
    pub decisions: Option<String>,
}

/// Every place where a client can name a model.
pub(super) const MODELS: [&str; 8] = [
    "/model",
    "/response/model",
    "/setup/model",
    "/session/model",
    "/session/audio/input/transcription/model",
    "/session/input_audio_transcription/model",
    "/session/delegation/responses/model",
    "/session/delegation/decisions/model",
];

impl Client<'_> {
    pub fn models(&self) -> impl Iterator<Item = &str> {
        let nested = [&self.response, &self.setup].map(|m| m.as_ref()?.model.as_deref());
        let session = self.session.as_ref().and_then(|s| s.model.as_deref());
        [self.model.as_deref(), session]
            .into_iter()
            .chain(nested)
            .flatten()
    }

    pub fn starts_turn(&self) -> bool {
        self.kind == "response.create"
            || self
                .client_content
                .as_ref()
                .is_some_and(|c| c.turn_complete == Some(true))
            || self
                .realtime_input
                .as_ref()
                .is_some_and(|i| i.activity_end.is_some())
    }
}

impl Session {
    pub(super) fn helpers(self) -> Helpers {
        let model = |m: Option<Model>| m.and_then(|m| m.model);
        let delegation = self.delegation.unwrap_or(Delegation {
            responses: None,
            decisions: None,
        });
        let audio = self.audio.and_then(|a| a.input?.transcription);
        Helpers {
            transcription: model(audio.or(self.input_audio_transcription)),
            responses: model(delegation.responses),
            decisions: model(delegation.decisions),
        }
    }

    pub fn helper_models(&self) -> impl Iterator<Item = &str> {
        let audio = self.audio.as_ref().and_then(|a| a.input.as_ref());
        let delegation = self.delegation.as_ref();
        [
            audio.and_then(|i| i.transcription.as_ref()),
            self.input_audio_transcription.as_ref(),
            delegation.and_then(|d| d.responses.as_ref()),
            delegation.and_then(|d| d.decisions.as_ref()),
        ]
        .into_iter()
        .filter_map(|m| m?.model.as_deref())
    }
}

#[derive(Deserialize)]
pub(super) struct Server<'a> {
    #[serde(rename = "type", borrow, default)]
    pub kind: Cow<'a, str>,
    pub stream_id: Option<String>,
    pub response_id: Option<String>,
    pub session_id: Option<String>,
    pub session: Option<Session>,
    pub response: Option<Response>,
    pub error: Option<Failure>,
    /// Live wraps the events of delegated work.
    #[serde(borrow)]
    pub event: Option<Delegated<'a>>,
    #[serde(alias = "serverContent")]
    pub server_content: Option<Content>,
    #[serde(alias = "toolCall")]
    pub tool_call: Option<IgnoredAny>,
    #[serde(alias = "usageMetadata")]
    pub usage_metadata: Option<IgnoredAny>,
}

#[derive(Deserialize)]
pub(super) struct Delegated<'a> {
    #[serde(rename = "type", borrow)]
    pub kind: Cow<'a, str>,
    pub response: Option<Response>,
}

#[derive(Deserialize)]
pub(super) struct Response {
    pub id: Option<String>,
    pub status: Option<String>,
    incomplete_details: Option<Incomplete>,
}

#[derive(Deserialize)]
struct Incomplete {
    reason: Option<String>,
}

impl Response {
    /// The provider goes on with another response by itself.
    pub fn is_steered(&self) -> bool {
        let details = self.incomplete_details.as_ref();
        details.and_then(|d| d.reason.as_deref()) == Some("steered")
    }
}

#[derive(Deserialize)]
pub(super) struct Failure {
    pub code: Option<String>,
    pub event_id: Option<String>,
}

/// Gemini Live content, from either side.
#[derive(Default, Deserialize)]
pub(super) struct Content {
    #[serde(alias = "modelTurn")]
    pub model_turn: Option<IgnoredAny>,
    #[serde(alias = "outputTranscription")]
    pub output_transcription: Option<IgnoredAny>,
    #[serde(alias = "turnComplete")]
    pub turn_complete: Option<bool>,
    pub interrupted: Option<bool>,
}

#[derive(Deserialize)]
struct RealtimeInput {
    #[serde(alias = "activityEnd")]
    activity_end: Option<IgnoredAny>,
}

/// The answer of a Responses upstream to an event other than response.create.
/// It can also refuse one with a plain error.
pub(in crate::engine) fn answers_control(kind: &str) -> bool {
    matches!(kind, "response.steer.accepted" | "response.steer.failed")
        || kind.starts_with("response.inject.")
        || kind == "response.interrupt.accepted"
        || kind.starts_with("content_part_buffer.")
}

pub(in crate::engine) fn payload(frame: &Frame) -> Option<&[u8]> {
    match frame {
        Frame::Data(Message::Text(text)) => Some(text.as_bytes()),
        Frame::Data(Message::Binary(bytes)) => Some(bytes),
        Frame::Close(_) => None,
    }
}

/// HTTP status, type, code and message of an error event.
pub(in crate::engine) fn describe(error: &Error) -> (u16, &'static str, &'static str, String) {
    match error {
        Error::Unauthenticated => (
            401,
            "authentication_error",
            "invalid_api_key",
            "the gateway key is no longer valid".into(),
        ),
        Error::Forbidden => (
            403,
            "permission_error",
            "access_denied",
            "this model or operation is not allowed".into(),
        ),
        Error::Limit => (
            429,
            "rate_limit_error",
            "limit_exceeded",
            "a usage limit was reached".into(),
        ),
        Error::Upstream(crate::channel::Failure::Rejected(http::StatusCode::TOO_MANY_REQUESTS)) => {
            (
                429,
                "rate_limit_error",
                "upstream_rate_limited",
                "the upstream refused the connection because of its limits".into(),
            )
        }
        Error::InvalidRequest { field, reason } => (
            400,
            "invalid_request_error",
            "invalid_event",
            format!("{field}: {reason}"),
        ),
        Error::Conversion(detail) => (
            400,
            "invalid_request_error",
            "invalid_event",
            format!("{}: {}", detail.field, detail.reason),
        ),
        Error::State(error @ (StateError::Missing | StateError::Expired)) => (
            400,
            "invalid_request_error",
            "previous_response_not_found",
            error.to_string(),
        ),
        Error::Resource(resource::Error::NotFound) => (
            404,
            "invalid_request_error",
            "not_found",
            "a conversation or item was not found".into(),
        ),
        Error::Reply(_) | Error::Upstream(crate::channel::Failure::InvalidResponse(_)) => {
            (502, "server_error", "invalid_response", error.to_string())
        }
        error => (503, "server_error", "unavailable", error.to_string()),
    }
}

pub(in crate::engine) fn close(error: &Error) -> Frame {
    let (status, _, _, reason) = describe(error);
    Frame::Close(Some(Close {
        code: if status < 500 { 1008 } else { 1011 },
        reason,
    }))
}

/// Refuse one client event. Gemini Live has no error message, so its
/// connection ends.
pub(super) fn refusal(operation: Operation, request: &Client<'_>, error: &Error) -> Frame {
    let (status, kind, code, message) = describe(error);
    let mut detail = json!({ "type": kind, "code": code, "message": message });
    let event = match operation.dialect() {
        Dialect::Gemini => return close(error),
        Dialect::OpenAiResponses => {
            let mut event = json!({ "type": "error", "status": status, "error": detail });
            if let Some(stream) = &request.stream_id {
                event["stream_id"] = json!(stream);
            }
            event
        }
        _ => {
            detail["event_id"] = json!(request.event_id);
            json!({ "type": "error", "event_id": new_id(), "error": detail })
        }
    };
    Frame::Data(Message::Text(event.to_string()))
}
