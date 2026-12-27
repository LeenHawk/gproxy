//! The client's tool names and types belong to the exchange, not the provider.
mod bind;
mod builtin;
mod catalog;
mod restore;

use super::{
    Report, error,
    request::controls,
    signatures::{call_content, call_kind, code_content},
};
use crate::{ConversionError, state::Replay};
pub(crate) use bind::lower;
use gyrcora_ir::{Origin, generation::*};
use gyrcora_protocol::Dialect;
pub(crate) use restore::{Aliases, Restore};
use serde_json::Value;

/// Only the engine can supply saved material for this model and credential.
/// No field from the client is interpreted as a signature issued by another API.
pub(super) fn restore_history(
    input: &mut Input,
    target: Dialect,
    replay: &Replay,
    report: &Report,
) -> Result<(), ConversionError> {
    let Field::Value(items) = &mut input.items else {
        return Ok(());
    };
    for item in items {
        let Some(raw) = item.id.as_deref().and_then(|id| replay.find(id)) else {
            continue;
        };
        let block: Value =
            serde_json::from_str(raw).map_err(|_| error("input", "invalid saved replay block"))?;
        let seal = |format: Dialect, s: &str| Sealed {
            source: Origin {
                format: format.as_str().into(),
                issuer: Some(target.as_str().into()),
            },
            model: None,
            value: s.to_owned().into(),
        };
        let signature = |block: &Value| {
            let signature = block["thoughtSignature"].as_str()?;
            Some(seal(Dialect::Gemini, signature))
        };
        match &mut item.body {
            ItemBody::Reasoning(t) => {
                if let Some(data) = block["data"].as_str() {
                    t.redacted = Some(seal(Dialect::Claude, data));
                }
                if let (Some(signature), Some(text)) =
                    (block["signature"].as_str(), block["thinking"].as_str())
                {
                    t.text = vec![text.to_owned()];
                    t.encrypted = Some(seal(Dialect::Claude, signature));
                }
                if let Some(signature) = signature(&block) {
                    let text = block["text"].as_str().filter(|text| !text.is_empty());
                    t.text = text.map(str::to_owned).into_iter().collect();
                    t.encrypted = Some(signature);
                }
            }
            ItemBody::Message(message) => {
                let blocks = match &block {
                    Value::Array(blocks) => blocks.as_slice(),
                    block => std::slice::from_ref(block),
                };
                if blocks
                    .iter()
                    .any(|block| block["executableCode"].is_object())
                {
                    let status = item.status.as_deref();
                    restore_code(status, &mut message.content, blocks, signature, report);
                } else {
                    restore_parts(&mut message.content, blocks, signature, report);
                }
            }
            ItemBody::ToolCall(call) => {
                let saved = &block["functionCall"];
                let tool = &block["tool"];
                // Records without it only fit tools outside of a namespace. The gateway
                // chose the ID, whose prefix marks free-text calls.
                let kind = tool["kind"].as_str().unwrap_or(match &item.id {
                    Some(id) if id.starts_with("ctc_") => "custom",
                    _ => "function",
                });
                let args = Json(saved["args"].to_string().into());
                let content = call_content(
                    kind,
                    &ToolName {
                        namespace: tool["namespace"].as_str().map(str::to_owned),
                        name: saved["name"].as_str().unwrap_or_default().into(),
                    },
                    &match call.input {
                        ToolInput::Builtin { tool, .. } => ToolInput::Builtin { tool, input: args },
                        _ => ToolInput::Object(args),
                    },
                );
                if content == call_content(call_kind(call), &call.tool, &call.input) {
                    call.signature = signature(&block);
                } else {
                    report.loss("input.signature", "the signed call was changed");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The record also knows the language and the exact outcome, which the client does not see.
fn restore_code(
    status: Option<&str>,
    parts: &mut Vec<Part>,
    blocks: &[Value],
    signature: impl Fn(&Value) -> Option<Sealed>,
    report: &Report,
) {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let native = |block: &Value| {
        let (code, result) = (&block["executableCode"], &block["codeExecutionResult"]);
        let mut part = controls::part(match code.is_object() {
            true => Content::ExecutableCode {
                language: text(&code["language"])?.to_ascii_lowercase(),
                code: text(&code["code"])?,
            },
            false => Content::CodeResult {
                outcome: match result["outcome"].as_str()? {
                    "OUTCOME_OK" => "ok",
                    "OUTCOME_DEADLINE_EXCEEDED" => "deadline_exceeded",
                    _ => "failed",
                }
                .into(),
                output: text(&result["output"])?,
            },
        });
        part.signature = signature(block);
        Some(part)
    };
    let issued: Option<Vec<_>> = blocks.iter().map(native).collect();
    let issued = issued.filter(|issued| {
        let given = status.and_then(|status| code_content(Some(status), parts));
        given.is_some() && given == code_content(None, issued)
    });
    match issued {
        Some(issued) => *parts = issued,
        None => report.loss(
            "input.signature",
            "the signed code or its result was changed",
        ),
    }
}

/// Clients leave out empty parts, which can hold nothing but a signature.
fn restore_parts(
    parts: &mut Vec<Part>,
    blocks: &[Value],
    signature: impl Fn(&Value) -> Option<Sealed>,
    report: &Report,
) {
    let mut at = 0;
    for block in blocks {
        // Images are items of their own for the client.
        let Some(text) = block["text"].as_str() else {
            if signature(block).is_some() {
                report.loss("input.signature", "the client keeps the signed part apart");
            }
            continue;
        };
        let same = |part: &Part| matches!(&part.body, Content::Text(own) if own == text);
        match parts.get_mut(at) {
            Some(part) if same(part) => part.signature = signature(block),
            _ if text.is_empty() => {
                let mut empty = controls::text("");
                empty.signature = signature(block);
                if empty.signature.is_none() {
                    continue;
                }
                parts.insert(at, empty);
            }
            _ => {
                return report.loss("input.signature", "the signed text was changed");
            }
        }
        at += 1;
    }
}
