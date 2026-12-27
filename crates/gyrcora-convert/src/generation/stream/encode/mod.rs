//! IR events to native SSE records, one encoder per client protocol.
mod chat;
mod claude;
mod gemini;
mod responses;

use super::{
    super::overflow,
    fold::{Builder, Tail},
    native::{Context, Result},
    order::Order,
    track,
};
use gyrcora_ir::generation::{Delta, EventBody, GenerationError, ItemBody, ToolInput};
use gyrcora_protocol::Dialect;
use serde_json::Value;

pub trait Encode: Send {
    /// Bytes already in `out` stay valid when this fails.
    fn event(&mut self, event: EventBody, cx: &mut Context, out: &mut Vec<u8>) -> Result<()>;

    /// End the stream with the protocol's error record. Open items stay unfinished so
    /// that a client cannot mistake them for complete ones.
    fn fail(&mut self, failure: &GenerationError, cx: &mut Context, out: &mut Vec<u8>);
}

pub fn new(client: Dialect) -> Result<Box<dyn Encode>> {
    Ok(match client {
        Dialect::OpenAiChat => Box::new(chat::Encoder::new()),
        Dialect::OpenAiResponses => Box::new(responses::Encoder::new()),
        Dialect::Claude => Box::new(claude::Encoder::default()),
        Dialect::Gemini => Box::new(gemini::Encoder::default()),
        Dialect::OpenAi => return Err(super::error("dialect", "not a generation protocol")),
    })
}

pub(crate) fn sse(event: Option<&str>, data: &Value, out: &mut Vec<u8>) {
    if let Some(event) = event {
        out.extend_from_slice(b"event: ");
        out.extend_from_slice(event.as_bytes());
        out.push(b'\n');
    }
    out.extend_from_slice(b"data: ");
    // Writing a JSON value to memory cannot fail.
    let _ = serde_json::to_writer(&mut *out, data);
    out.extend_from_slice(b"\n\n");
}

fn seconds() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Sources can send raw reasoning and a summary of it. Clients with one reasoning
/// field get whichever starts first.
#[derive(Default)]
pub(crate) struct Visible {
    summary: Option<usize>,
    raw: bool,
}

impl Visible {
    pub(crate) fn text(&mut self, delta: Delta, cx: &mut Context) -> Option<String> {
        match delta {
            Delta::Reasoning(text) if self.summary.is_none() => {
                self.raw = true;
                Some(text)
            }
            Delta::Summary { index, text } if !self.raw => {
                let previous = self.summary.replace(index);
                Some(match previous {
                    Some(previous) if previous != index => format!("\n\n{text}"),
                    _ => text,
                })
            }
            _ => {
                let reason = "the client has one reasoning field, the other form is dropped";
                cx.report.loss("reasoning", reason);
                None
            }
        }
    }
}

/// Plain text input needs a whole object where the client only knows JSON arguments.
fn text_input(body: &ItemBody) -> bool {
    matches!(body, ItemBody::ToolCall(call) if matches!(call.input, ToolInput::Text(_)))
}

/// What a failure means to the client, whatever protocol it came from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    RateLimit,
    Overloaded,
    Overflow,
    Invalid,
    Other,
}

pub(crate) fn classify(failure: &GenerationError) -> Class {
    let code = failure.code.as_deref().unwrap_or_default();
    if overflow::exceeded(code, &failure.message) {
        return Class::Overflow;
    }
    match code {
        "429"
        | "rate_limit_error"
        | "rate_limit_exceeded"
        | "RESOURCE_EXHAUSTED"
        | "insufficient_quota" => Class::RateLimit,
        "503" | "529" | "overloaded_error" | "server_is_overloaded" | "UNAVAILABLE" => {
            Class::Overloaded
        }
        "400"
        | "invalid_request_error"
        | "invalid_prompt"
        | "INVALID_ARGUMENT"
        | "request_too_large" => Class::Invalid,
        _ => Class::Other,
    }
}
