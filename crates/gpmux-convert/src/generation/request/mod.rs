//! Generation requests between native JSON and the shared IR.
//! Each dialect has one decoder and one encoder. Neither knows the other side.
use super::base64;
mod chat;
mod claude;
mod controls;
mod fields;
mod gemini;
mod history;
mod media;
pub(super) mod names;
mod responses;
mod schema;
mod tools;

use crate::ConversionError;
use gpmux_ir::generation::Input;
use gpmux_protocol::Dialect;
use serde_json::Value;

type Result<T> = std::result::Result<T, ConversionError>;

pub(super) fn accepts_count(d: Dialect, model: &str) -> bool {
    match d {
        Dialect::OpenAiChat => true,
        Dialect::Gemini => gemini::accepts_count(model),
        _ => false,
    }
}

pub(super) fn decode(dialect: Dialect, body: Value, report: &mut super::Report) -> Result<Input> {
    match dialect {
        Dialect::OpenAiChat => chat::decode(body, report),
        Dialect::OpenAiResponses => responses::decode(body, report),
        Dialect::Claude => claude::decode(body, report),
        Dialect::Gemini => gemini::decode(body, report),
        Dialect::OpenAi => Err(super::error("dialect", "not a generation dialect")),
    }
}

pub(super) fn encode(dialect: Dialect, input: Input, report: &mut super::Report) -> Result<Value> {
    match dialect {
        Dialect::OpenAiChat => chat::encode(input, report),
        Dialect::OpenAiResponses => responses::encode(input, report),
        Dialect::Claude => claude::encode(input, report),
        Dialect::Gemini => gemini::encode(input, report),
        Dialect::OpenAi => Err(super::error("dialect", "not a generation dialect")),
    }
}
