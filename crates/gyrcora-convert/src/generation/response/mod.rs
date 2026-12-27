//! Complete responses between native JSON and the shared IR.
//!
//! Each dialect has one decoder and one encoder, and neither knows the other side.
//! Streams pass fragments through the same code: minimal documents around one piece,
//! and items without a response around them. Whatever only a whole response can show
//! is reported when the client is not streaming.
pub(crate) mod cite;
mod decode;
mod encode;
pub(crate) mod fields;
pub(crate) mod items;
pub(crate) mod media;
mod replay;
pub(crate) mod usage;

use super::{Options, Report, error, id};
use crate::ConversionError;
use gyrcora_ir::generation::{Finish, Output, Status};
use gyrcora_protocol::Dialect;
use serde_json::Value;

/// The ID that a Claude client sees for a call.
pub(crate) use encode::claude::call_id as call_id_for_claude;
/// Save an item's signed native content for later turns of a Responses client. Stream
/// encoders call it once a tool call or a reasoning item is complete.
pub(crate) use replay::keep;

/// Why a Responses client loses a credential.
pub(crate) const UNKEPT: &str =
    "the response is not stored, and the client did not ask for encrypted reasoning";

pub(crate) use encode::responses::CODE;
/// Citations that stream encoders write apart from their text.
pub(crate) use encode::{
    chat::annotation as chat_annotation,
    claude::{encode_citation as claude_citation, unverified as claude_unverified},
    gemini::Grounding,
    responses::annotation as responses_annotation,
};

pub(crate) type Result<T> = std::result::Result<T, ConversionError>;

pub(crate) fn decode(dialect: Dialect, body: Value, report: &mut Report) -> Result<Output> {
    if let Some(failure) = decode::failure(&body) {
        return Ok(Output {
            status: Some(Status::Failed(failure)),
            ..Output::default()
        });
    }
    let mut output = match dialect {
        Dialect::OpenAiChat => decode::chat::decode(body, report),
        Dialect::OpenAiResponses => decode::responses::decode(body, report),
        Dialect::Claude => decode::claude::decode(body, report),
        Dialect::Gemini => decode::gemini::decode(body, report),
        Dialect::OpenAi => return Err(error("dialect", "not a generation protocol")),
    }?;
    // Several protocols report a plain stop next to pending tool calls.
    for candidate in &mut output.candidates {
        if matches!(candidate.finish, Some(Finish::EndTurn))
            && candidate.items.iter().any(items::calls_client)
        {
            candidate.finish = Some(Finish::ToolCalls);
        }
    }
    Ok(output)
}

pub(crate) fn encode(
    dialect: Dialect,
    mut output: Output,
    options: &Options,
    report: &mut Report,
) -> Result<Value> {
    // Only Responses can show a response that did not end with an answer.
    if dialect != Dialect::OpenAiResponses {
        match output.status.take() {
            Some(Status::Failed(failure)) => {
                return Err(error("response.error", failure.message));
            }
            Some(Status::Cancelled) => {
                return Err(error("response.status", "the response was cancelled"));
            }
            Some(Status::Queued | Status::InProgress) => {
                return Err(error("response.status", "the response has not finished"));
            }
            Some(Status::Completed | Status::Incomplete { .. }) | None => {}
        }
        if dialect != Dialect::Gemini
            && (!output.prompt_safety.is_empty()
                || output.candidates.iter().any(|c| !c.safety.is_empty()))
        {
            report.loss("safety", "the client has no safety ratings");
        }
    }
    for candidate in &mut output.candidates {
        candidate.items = items::flatten(std::mem::take(&mut candidate.items));
        items::ground(candidate);
        if candidate.continuation_token.is_some() && dialect != Dialect::Gemini {
            report.loss("continuationToken", "the client cannot continue this turn");
        }
    }
    match dialect {
        Dialect::OpenAiChat => encode::chat::encode(output, options, report),
        Dialect::OpenAiResponses => encode::responses::encode(output, options, report),
        Dialect::Claude => encode::claude::encode(output, options, report),
        Dialect::Gemini => encode::gemini::encode(output, options, report),
        Dialect::OpenAi => Err(error("dialect", "not a generation protocol")),
    }
}
