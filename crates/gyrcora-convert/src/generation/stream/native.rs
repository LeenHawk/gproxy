//! Whole native values are mapped by the response codecs, so streams and complete
//! responses share one mapping for tools, signatures, citations, usage and endings.
use super::{Options, Report, decode, encode, error, response};
use crate::ConversionError;
use gyrcora_ir::generation::{Candidate, Finish, Item, Output};
use gyrcora_protocol::{
    Dialect::{self, *},
    Rest,
};
use serde_json::{Value, json};

pub type Result<T> = std::result::Result<T, ConversionError>;

pub struct Context {
    pub upstream: Dialect,
    pub client: Dialect,
    pub options: Options,
    pub report: Report,
    held: usize,
    seen: Vec<&'static str>,
}

impl Context {
    pub fn new(upstream: Dialect, client: Dialect, options: Options) -> Self {
        Self {
            upstream,
            client,
            report: options.report.clone(),
            options,
            held: 0,
            seen: Vec::new(),
        }
    }

    /// Transfer this decoder's retained bytes to the group budget.
    pub(super) fn take_held(&mut self) -> usize {
        std::mem::take(&mut self.held)
    }

    /// Count bytes that stay in memory until the response ends.
    pub fn hold(&mut self, bytes: usize) -> Result<()> {
        self.held += bytes;
        if self.held > self.options.document_limit {
            let limit = self.options.document_limit;
            return Err(error(
                "stream",
                format!("buffered output exceeds {limit} bytes"),
            ));
        }
        Ok(())
    }

    /// Report undeclared fields once per location, not once per event.
    pub fn unknown(&mut self, path: &'static str, rest: &Rest) {
        if rest.is_empty() || self.seen.contains(&path) {
            return;
        }
        self.seen.push(path);
        for name in rest.keys() {
            self.report.unknown(&format!("{path}.{name}"));
        }
    }

    pub fn decode(&mut self, body: Value) -> Result<Output> {
        match self.options.wires.upstream {
            Some(wire) => (wire.decode_response)(body, &mut self.report),
            None => response::decode(self.upstream, body, &mut self.report),
        }
    }

    pub fn decoder(&self) -> Result<Box<dyn decode::Decode>> {
        match self.options.wires.upstream {
            Some(wire) => Ok((wire.decoder)()),
            None => decode::new(self.upstream),
        }
    }

    pub fn encoder(&self) -> Result<Box<dyn encode::Encode>> {
        match self.options.wires.client {
            Some(wire) => Ok((wire.encoder)()),
            None => encode::new(self.client),
        }
    }

    /// Decode a Chat message, a Responses item, a Claude block or a Gemini part.
    pub fn decode_piece(&mut self, piece: Value) -> Result<Vec<Item>> {
        let body = match self.upstream {
            OpenAiChat => json!({
                "id": "", "object": "chat.completion", "created": 0, "model": "",
                "choices": [{
                    "index": 0, "finish_reason": "stop", "logprobs": null, "message": piece,
                }],
            }),
            OpenAiResponses => json!({
                "id": "", "object": "response", "created_at": 0, "model": "",
                "status": "completed", "error": null, "incomplete_details": null,
                "instructions": null, "metadata": null, "parallel_tool_calls": true,
                "temperature": null, "tool_choice": "auto", "tools": [], "top_p": null,
                "output": [piece],
            }),
            Claude => json!({
                "id": "", "type": "message", "role": "assistant", "model": "",
                "content": [piece], "stop_reason": "end_turn", "stop_sequence": null,
                "usage": {"input_tokens": 0, "output_tokens": 0},
            }),
            _ => json!({
                "candidates": [{
                    "index": 0, "finishReason": "STOP",
                    "content": {"role": "model", "parts": [piece]},
                }],
            }),
        };
        let output = self.decode(body)?;
        Ok(output
            .candidates
            .into_iter()
            .flat_map(|c| c.items)
            .collect())
    }

    /// Encode a response body under the client's ID and model.
    pub fn encode(&mut self, output: Output) -> Result<Value> {
        match self.options.wires.client {
            Some(wire) => (wire.encode_response)(output, &self.options, &mut self.report),
            None => response::encode(self.client, output, &self.options, &mut self.report),
        }
    }

    /// Encode items alone, as the native candidate that would contain them.
    pub fn encode_items(&mut self, items: Vec<Item>) -> Result<Value> {
        let mut body = self.encode(Output {
            candidates: vec![Candidate {
                index: 0,
                items,
                finish: Some(Finish::EndTurn),
                continuation_token: None,
                logprobs: Vec::new(),
                grounding: Vec::new(),
                safety: Vec::new(),
            }],
            ..Output::default()
        })?;
        Ok(match self.client {
            OpenAiChat => body["choices"][0]["message"].take(),
            Gemini => body["candidates"][0].take(),
            _ => body,
        })
    }

    /// The Responses items, Claude blocks or Gemini parts of an item.
    pub fn encode_pieces(&mut self, item: Item) -> Result<Vec<Value>> {
        let mut body = self.encode_items(vec![item])?;
        let list = match self.client {
            OpenAiResponses => body["output"].take(),
            Claude => body["content"].take(),
            _ => body["content"]["parts"].take(),
        };
        Ok(match list {
            Value::Array(list) => list,
            _ => Vec::new(),
        })
    }
}

/// Decode a native event, naming the event kind when it does not match its declaration.
pub fn parse<T: serde::de::DeserializeOwned>(data: &[u8], what: &str) -> Result<T> {
    serde_json::from_slice(data).map_err(|e| error(what, e.to_string()))
}

/// Declared native values always serialize to JSON.
pub fn value<T: serde::Serialize>(value: &T, what: &str) -> Result<Value> {
    serde_json::to_value(value).map_err(|e| error(what, e.to_string()))
}

/// A native non-negative index.
pub fn index(value: i64, field: &str) -> Result<usize> {
    usize::try_from(value).map_err(|_| error(field, "index is negative"))
}
