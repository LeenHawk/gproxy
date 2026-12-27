//! Client events that act on a running response.
use super::{Items, failure::Failure, raw};
use crate::wire::openai::responses::steering::SteerInput;
use serde_json::{Value, json, value::RawValue};
use tokio::sync::OwnedSemaphorePermit;

pub(super) const NOT_FOUND: &str = "response_not_found";
pub(super) const COMPLETED: &str = "response_already_completed";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Interrupt,
    Steer,
    Inject,
}

pub(super) struct Control {
    pub action: Action,
    pub response: String,
    pub input: Option<Box<RawValue>>,
    pub permit: OwnedSemaphorePermit,
}

impl Control {
    /// Hands the input back, so that the client can send it in a new request.
    pub fn refusal(&self, code: &str, message: &str, sequence: i64) -> Value {
        let mut event = match self.action {
            Action::Steer => steer_failed(None, &self.response, &self.input, code, message),
            // No other codes are defined for a refused injection.
            Action::Inject if matches!(code, NOT_FOUND | COMPLETED) => json!({
                "type": "response.inject.failed",
                "response_id": self.response,
                "input": self.input,
                "error": { "code": code, "message": message },
            }),
            _ => return Failure::new(400, code, message).into_event(),
        };
        event["sequence_number"] = sequence.into();
        event
    }
}

fn steer_failed(
    id: Option<&str>,
    previous: &str,
    input: &Option<Box<RawValue>>,
    code: &str,
    message: &str,
) -> Value {
    let mut steer = json!({ "previous_response_id": previous, "input": input });
    if let Some(id) = id {
        steer["id"] = id.into();
    }
    json!({
        "type": "response.steer.failed",
        "steer": steer,
        "error": { "type": "invalid_request_error", "code": code, "message": message },
    })
}

/// An accepted steering whose successor has not started.
pub(super) struct Steer {
    pub id: String,
    pub previous: String,
    input: Option<Box<RawValue>>,
    pub items: Items,
}

impl Steer {
    /// None if the input is not text or user messages.
    pub fn read(control: &mut Control) -> Option<Self> {
        let input = control.input.as_ref()?;
        let items = match serde_json::from_str(input.get()).ok()? {
            SteerInput::Text(text) => vec![raw(&json!({
                "type": "message",
                "role": "user",
                "content": text,
            }))],
            SteerInput::Messages(messages) if messages.is_empty() => return None,
            _ => serde_json::from_str(input.get()).ok()?,
        };
        Some(Self {
            id: format!("steer_{}", super::super::new_id()),
            previous: control.response.clone(),
            input: control.input.take(),
            items,
        })
    }

    pub fn accepted(&self) -> Value {
        json!({ "type": "response.steer.accepted", "steer": self.reference() })
    }

    pub fn pending(&self, required: Vec<Value>) -> Value {
        json!({
            "type": "response.steer.pending",
            "steer": self.reference(),
            "reason": "tool_results_required",
            "required_input": required,
        })
    }

    pub fn failed(&self, code: &str, message: &str) -> Value {
        steer_failed(Some(&self.id), &self.previous, &self.input, code, message)
    }

    fn reference(&self) -> Value {
        json!({ "id": self.id, "previous_response_id": self.previous })
    }
}

/// None unless this is an array with at least one object.
pub(super) fn injected(input: Option<&RawValue>) -> Option<Items> {
    let items: Items = serde_json::from_str(input?.get()).ok()?;
    let objects = items.iter().all(|item| item.get().starts_with('{'));
    (objects && !items.is_empty()).then_some(items)
}
