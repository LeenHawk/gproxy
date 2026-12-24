//! Signed native content that a Responses client cannot carry.
//!
//! The content of a saved block is the native Claude block or Gemini part. A message with
//! several Gemini parts is saved as an array of them, in order. Names are those of the
//! item, and IDs the gateway made up for calls without one are left out.
//! A streamed call is saved when it starts, so its `args` are empty: the client has them.
use super::{
    Result,
    items::{GATEWAY_CALL, unseal},
    media,
};
use crate::state::Replay;
use gpmux_ir::{
    generation::{Attachment, Content, Item, ItemBody, Json, Part, Thought, ToolCall, ToolInput},
    media::Source,
};
use gpmux_protocol::Dialect::{Claude, Gemini};
use serde_json::{Value, json};

/// Does nothing for content without a signature of Claude or Gemini. Return whether the
/// credential is kept.
pub(in crate::generation) fn keep(item: &Item, item_id: &str, replay: &Replay) -> Result<bool> {
    let block = match &item.body {
        ItemBody::Reasoning(thought) => reasoning(thought),
        ItemBody::ToolCall(call) => tool_call(call),
        ItemBody::Message(message) => parts(&message.content),
        _ => None,
    };
    let Some(block) = block else {
        return Ok(false);
    };
    replay.keep(item_id, block.to_string());
    Ok(true)
}

fn reasoning(thought: &Thought) -> Option<Value> {
    let text = thought.text.concat();
    if let Some(signature) = unseal(&thought.encrypted, Claude) {
        return Some(json!({"type": "thinking", "thinking": text, "signature": signature}));
    }
    if let Some(data) = unseal(&thought.redacted, Claude) {
        return Some(json!({"type": "redacted_thinking", "data": data}));
    }
    let signature = unseal(&thought.encrypted, Gemini)?;
    Some(json!({"text": text, "thought": true, "thoughtSignature": signature}))
}

fn tool_call(call: &ToolCall) -> Option<Value> {
    let signature = unseal(&call.signature, Gemini)?;
    let args = match &call.input {
        ToolInput::Arguments(bytes) | ToolInput::Object(Json(bytes)) if !bytes.is_empty() => {
            serde_json::from_slice(bytes).ok()?
        }
        ToolInput::Text(input) => json!({"input": input}),
        _ => json!({}),
    };
    let mut native = json!({"name": call.tool.name, "args": args});
    if let Some(id) = call
        .call_id
        .as_ref()
        .filter(|id| !id.starts_with(GATEWAY_CALL))
    {
        native["id"] = id.as_str().into();
    }
    Some(json!({"functionCall": native, "thoughtSignature": signature}))
}

/// The signature of one part can depend on the ones before it.
pub(super) fn parts(parts: &[Part]) -> Option<Value> {
    if !parts
        .iter()
        .any(|part| unseal(&part.signature, Gemini).is_some())
    {
        return None;
    }
    let mut native: Vec<_> = parts
        .iter()
        .filter_map(|part| {
            let mut value = match &part.body {
                Content::Text(text) | Content::Refusal(text) => json!({"text": text}),
                Content::Media(attachment) => blob(attachment)?,
                Content::ExecutableCode { language, code } => {
                    json!({"executableCode": {"language": language.to_uppercase(), "code": code}})
                }
                Content::CodeResult { outcome, output } => json!({"codeExecutionResult": {
                    "outcome": super::encode::gemini::outcome(outcome), "output": output,
                }}),
                _ => return None,
            };
            if let Some(signature) = unseal(&part.signature, Gemini) {
                value["thoughtSignature"] = signature.into();
            }
            Some(value)
        })
        .collect();
    match native.len() {
        0 => None,
        1 => native.pop(),
        _ => Some(native.into()),
    }
}

fn blob(attachment: &Attachment) -> Option<Value> {
    let mime = attachment.media.content_type.as_deref();
    match &attachment.media.source {
        Source::Inline(data) => {
            Some(json!({"inlineData": {"mimeType": mime?, "data": media::base64(data)}}))
        }
        Source::Uri(uri) | Source::FileId(uri) => {
            Some(json!({"fileData": {"mimeType": mime, "fileUri": uri}}))
        }
        Source::Stream(_) | Source::Managed(_) => None,
    }
}
