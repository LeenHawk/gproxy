//! Takes the reasoning of earlier turns out of a request, for a provider that
//! does not forward it. Only the history is visited. Tool arguments and the
//! controls of the new answer stay as they are.
use crate::{
    protocol::{Dialect, Operation, OperationKind},
    transport::{Body, Request},
};
use http::header::CONTENT_LENGTH;
use serde_json::Value;

/// Whether a request of this operation can hold earlier reasoning.
pub(super) fn carried(operation: Operation) -> bool {
    matches!(
        operation.kind(),
        OperationKind::GenerateContent
            | OperationKind::CountTokens
            | OperationKind::CompactContent
            | OperationKind::CreateConversation
            | OperationKind::CreateConversationItems
            | OperationKind::CreateInteraction
    )
}

/// Expects a buffered body.
pub(super) fn strip_request(operation: Operation, request: &mut Request) {
    if let Body::Complete(bytes) = &mut request.body
        && let Some(body) = strip(operation, bytes)
    {
        *bytes = body.to_string().into();
        request.headers.remove(CONTENT_LENGTH);
    }
}

/// None if there is nothing to remove.
pub(in crate::engine) fn strip(operation: Operation, bytes: &[u8]) -> Option<Value> {
    let mut body: Value = serde_json::from_slice(bytes).ok()?;
    let changed = match operation.dialect() {
        Dialect::Claude => messages(&mut body, &[]),
        Dialect::OpenAiChat => messages(
            &mut body,
            &["reasoning", "reasoning_content", "reasoning_details"],
        ),
        Dialect::OpenAiResponses => ["input", "items"]
            .into_iter()
            .filter_map(|name| {
                list(&mut body, name).map(|items| retain(items, |i| !is_thinking(i)))
            })
            .fold(false, |changed, removed| changed | removed),
        Dialect::Gemini if operation.kind() == OperationKind::CreateInteraction => {
            list(&mut body, "input").is_some_and(steps)
        }
        Dialect::Gemini => {
            let mut changed = contents(&mut body);
            // A token count can wrap the whole request.
            for name in ["generateContentRequest", "generate_content_request"] {
                changed |= body.get_mut(name).is_some_and(contents);
            }
            changed
        }
        Dialect::OpenAi => false,
    };
    changed.then_some(body)
}

fn list<'a>(value: &'a mut Value, name: &str) -> Option<&'a mut Vec<Value>> {
    value.get_mut(name)?.as_array_mut()
}

/// Whether anything was removed.
fn retain(items: &mut Vec<Value>, keep: impl FnMut(&mut Value) -> bool) -> bool {
    let before = items.len();
    items.retain_mut(keep);
    items.len() != before
}

fn is_thinking(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking" | "reasoning")
    )
}

fn messages(body: &mut Value, fields: &[&str]) -> bool {
    let Some(messages) = list(body, "messages") else {
        return false;
    };
    let mut changed = false;
    messages.retain_mut(|message| {
        let mut removed = false;
        if let Some(message) = message.as_object_mut() {
            for name in fields {
                removed |= message.remove(*name).is_some();
            }
        }
        if let Some(content) = list(message, "content") {
            removed |= retain(content, |block| !is_thinking(block));
        }
        changed |= removed;
        // A message of nothing but reasoning is not valid without it.
        !removed || !is_empty(message)
    });
    changed
}

fn is_empty(message: &Value) -> bool {
    let given = |name: &str| message.get(name).is_some_and(|value| !value.is_null());
    let content = match message.get("content") {
        Some(Value::Array(blocks)) => !blocks.is_empty(),
        _ => given("content"),
    };
    !content
        && !["tool_calls", "function_call", "refusal", "audio"]
            .into_iter()
            .any(given)
}

fn steps(steps: &mut Vec<Value>) -> bool {
    let mut changed = retain(steps, |step| step["type"] != "thought");
    for step in steps.iter_mut().filter_map(Value::as_object_mut) {
        changed |= step.remove("signature").is_some();
    }
    changed
}

fn contents(body: &mut Value) -> bool {
    let Some(contents) = list(body, "contents") else {
        return false;
    };
    let mut changed = false;
    contents.retain_mut(|content| {
        let Some(parts) = list(content, "parts") else {
            return true;
        };
        let removed = retain(parts, |part| {
            if part["thought"] == true {
                return false;
            }
            let Some(part) = part.as_object_mut() else {
                return true;
            };
            let signed = part.remove("thoughtSignature").is_some()
                | part.remove("thought_signature").is_some();
            changed |= signed;
            if signed {
                part.remove("thought");
            }
            // Some parts hold nothing but a signature.
            !signed || !part.is_empty()
        });
        changed |= removed;
        !removed || !parts.is_empty()
    });
    changed
}
