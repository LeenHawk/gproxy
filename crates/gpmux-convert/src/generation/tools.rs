//! The client's tool names and schemas belong to the exchange, not the provider.
use super::{error, request::names};
use crate::{ConversionError, state::Replay};
use gpmux_ir::{Origin, generation::*};
use gpmux_protocol::Dialect;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone)]
pub(super) struct Aliases(HashMap<String, Alias>);
#[derive(Clone)]
struct Alias {
    original: ToolName,
    wrapped: bool,
}

impl Aliases {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn new(tools: &Field<Vec<Tool>>, target: Dialect) -> Result<Self, ConversionError> {
        let mut aliases = Self(HashMap::new());
        if let Field::Value(tools) = tools {
            for tool in tools {
                if let ToolKind::Namespace(members) = &tool.kind {
                    for member in members {
                        aliases.add(target, member, Some(tool.name.clone()))?;
                    }
                } else {
                    aliases.add(target, tool, None)?;
                }
            }
        }
        Ok(aliases)
    }

    fn add(
        &mut self,
        target: Dialect,
        tool: &Tool,
        namespace: Option<String>,
    ) -> Result<(), ConversionError> {
        if !matches!(
            tool.kind,
            ToolKind::Function { .. } | ToolKind::Custom { .. }
        ) {
            return Ok(());
        }
        let wrapped = matches!(target, Dialect::Gemini | Dialect::Claude)
            && matches!(tool.kind, ToolKind::Custom { .. });
        let original = ToolName {
            name: tool.name.clone(),
            namespace,
        };
        let wire = names::wire(target, &original);
        if !wrapped && wire == original.name && original.namespace.is_none() {
            return Ok(());
        }
        if self.0.insert(wire, Alias { original, wrapped }).is_some() {
            return Err(error("tools", "ambiguous tool name after conversion"));
        }
        Ok(())
    }

    /// Returns true if the upstream function is wrapping a free-text call.
    pub fn restore(&self, call: &mut ToolCall) -> bool {
        let Some(alias) = self.0.get(&call.tool.name) else {
            return false;
        };
        call.tool.name.clone_from(&alias.original.name);
        call.tool.namespace.clone_from(&alias.original.namespace);
        alias.wrapped
    }

    pub fn restore_output(&self, output: &mut Output) -> Result<(), ConversionError> {
        if self.0.is_empty() {
            return Ok(());
        }
        for item in output.candidates.iter_mut().flat_map(|c| &mut c.items) {
            if let ItemBody::ToolCall(call) = &mut item.body
                && self.restore(call)
            {
                let input = match &call.input {
                    ToolInput::Object(Json(bytes)) | ToolInput::Arguments(bytes) => {
                        unwrap_input(bytes)?
                    }
                    _ => return Err(error("tool", "missing wrapped input")),
                };
                call.input = ToolInput::Text(input);
            }
        }
        Ok(())
    }
}

pub(super) fn unwrap_input(bytes: &[u8]) -> Result<String, ConversionError> {
    #[derive(serde::Deserialize)]
    struct Wrapper {
        input: String,
    }
    serde_json::from_slice::<Wrapper>(bytes)
        .map(|w| w.input)
        .map_err(|_| error("tool.input", "expected a wrapped text input"))
}

/// Only the engine can supply saved material for this model and credential.
/// No field from the client is interpreted as a signature issued by another API.
pub(super) fn restore_history(
    input: &mut Input,
    target: Dialect,
    replay: &Replay,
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
        let seal = |s: &str| Sealed {
            source: Origin {
                format: target.as_str().into(),
                issuer: None,
            },
            model: input.model.clone(),
            value: s.to_owned().into(),
        };
        match (&mut item.body, target) {
            (ItemBody::Reasoning(t), Dialect::Claude) => {
                if let Some(data) = block["data"].as_str() {
                    t.redacted = Some(seal(data));
                }
                if let (Some(signature), Some(text)) =
                    (block["signature"].as_str(), block["thinking"].as_str())
                {
                    t.text = vec![text.to_owned()];
                    t.encrypted = Some(seal(signature));
                }
            }
            (ItemBody::Message(message), Dialect::Gemini) => {
                let blocks = block
                    .as_array()
                    .map_or_else(|| std::slice::from_ref(&block), Vec::as_slice);
                for (part, b) in message.content.iter_mut().zip(blocks) {
                    if let Content::Text(text) = &part.body
                        && b["text"].as_str() == Some(text.as_str())
                    {
                        part.signature = b["thoughtSignature"].as_str().map(seal);
                    }
                }
            }
            (ItemBody::ToolCall(call), Dialect::Gemini) => {
                call.signature = block["thoughtSignature"].as_str().map(seal);
            }
            (ItemBody::Reasoning(t), Dialect::Gemini) => {
                t.encrypted = block["thoughtSignature"].as_str().map(seal);
                t.text = block["text"]
                    .as_str()
                    .map(str::to_owned)
                    .into_iter()
                    .collect();
            }
            _ => {}
        }
    }
    Ok(())
}
