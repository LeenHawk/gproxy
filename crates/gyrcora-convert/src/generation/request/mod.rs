//! Generation requests between native JSON and the shared IR.
//! Each dialect has one decoder and one encoder. Neither knows the other side.
use super::base64;
mod chat;
mod claude;
pub(crate) mod controls;
pub(crate) mod fields;
pub(crate) mod gemini;
pub(crate) mod history;
mod hosted;
pub(crate) mod mcp;
pub(crate) mod media;
pub(crate) mod names;
mod responses;
mod schema;
pub(crate) mod tools;

use crate::ConversionError;
use gyrcora_ir::generation::Input;
use gyrcora_protocol::Dialect;
use serde_json::Value;

pub(crate) type Result<T> = std::result::Result<T, ConversionError>;

pub(super) fn accepts_count(d: Dialect, model: &str) -> bool {
    match d {
        Dialect::OpenAiChat => true,
        Dialect::Gemini => gemini::accepts_count(model),
        _ => false,
    }
}

pub(crate) fn decode(dialect: Dialect, body: Value, report: &mut super::Report) -> Result<Input> {
    match dialect {
        Dialect::OpenAiChat => chat::decode(body, report),
        Dialect::OpenAiResponses => responses::decode(body, report),
        Dialect::Claude => claude::decode(body, report),
        Dialect::Gemini => gemini::decode(body, report),
        Dialect::OpenAi => Err(super::error("dialect", "not a generation dialect")),
    }
}

/// For requests whose reply cannot call a tool.
pub(crate) fn encode(
    dialect: Dialect,
    mut input: Input,
    report: &mut super::Report,
) -> Result<Value> {
    super::tools::lower(&mut input, dialect, false, report);
    encode_lowered(dialect, input, report)
}

/// Expects tools under the names that the target will see.
pub(crate) fn encode_lowered(
    dialect: Dialect,
    input: Input,
    report: &mut super::Report,
) -> Result<Value> {
    match dialect {
        Dialect::OpenAiChat => chat::encode(input, report),
        Dialect::OpenAiResponses => responses::encode(input, report),
        Dialect::Claude => claude::encode(input, report),
        Dialect::Gemini => gemini::encode(input, report),
        Dialect::OpenAi => Err(super::error("dialect", "not a generation dialect")),
    }
}
