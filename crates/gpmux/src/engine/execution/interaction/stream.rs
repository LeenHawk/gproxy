//! Interaction events: live ones are folded into the steps to store, stored
//! steps are written as events again.
use super::{Issuer, Turn};
use crate::{
    Error,
    api::invalid,
    convert::codec::{Event, Framing, Records},
    protocol::gemini::interactions::InteractionDelta,
    transport::{Body, StreamError},
};
use bytes::Bytes;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write};

struct Live {
    turn: Turn,
    issuer: Issuer,
    frames: Records,
    steps: Steps,
    failed: bool,
}

pub(super) fn watch(turn: Turn, issuer: Issuer, frames: Records) -> Body {
    let live = Live {
        steps: Steps::new(turn.records.limit),
        turn,
        issuer,
        frames,
        failed: false,
    };
    Body::Stream(Box::pin(futures_util::stream::try_unfold(
        live,
        |mut live| async move { Ok(live.next().await?.map(|record| (record, live))) },
    )))
}

impl Live {
    async fn next(&mut self) -> Result<Option<Bytes>, StreamError> {
        while let Some(record) = self.frames.next(Framing::Sse).await? {
            // The upstream is still read to its end after an error.
            if !self.failed {
                return self.event(record).await.map(Some);
            }
        }
        Ok(None)
    }

    async fn event(&mut self, record: Bytes) -> Result<Bytes, StreamError> {
        let Some(parsed) = Event::parse(&record) else {
            return Ok(record);
        };
        if parsed.data.as_ref() == b"[DONE]" {
            return Ok(record);
        }
        let mut event: Value = serde_json::from_slice(&parsed.data).map_err(broken)?;
        let kind = event["event_type"].as_str().unwrap_or_default().to_owned();
        match kind.as_str() {
            "interaction.created" => self.turn.identify(&mut event["interaction"]),
            "interaction.status_update" => {
                event["interaction_id"] = self.turn.id.as_str().into();
            }
            "interaction.completed" => {
                self.turn.identify(&mut event["interaction"]);
                if let Err(error) = self.commit(&event["interaction"]).await {
                    tracing::error!(%error, "interaction not stored");
                    self.failed = true;
                    event = json!({ "event_type": "error", "error": {
                        "code": "internal", "message": "the interaction could not be stored",
                    }});
                }
            }
            "step.start" | "step.delta" => {
                if self.turn.store {
                    let size = parsed.data.len();
                    self.steps.push(&kind, event, size).map_err(broken)?;
                }
                return Ok(record);
            }
            _ => return Ok(record),
        }
        let mut out = String::new();
        sse(&event, &mut out);
        Ok(out.into())
    }

    async fn commit(&mut self, interaction: &Value) -> Result<(), Error> {
        if !self.turn.store {
            return Ok(());
        }
        let mut interaction = interaction.clone();
        let truncated = interaction["status"] == "incomplete";
        interaction["steps"] = self.steps.finish(truncated)?.into();
        self.turn.commit(self.issuer.clone(), interaction).await
    }
}

fn broken(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> StreamError {
    StreamError::Processing(error.into())
}

pub(in crate::engine::execution) struct Steps {
    open: BTreeMap<u64, Step>,
    left: usize,
}

struct Step {
    native: Value,
    arguments: String,
}

impl Steps {
    pub(in crate::engine::execution) fn new(limit: usize) -> Self {
        Self {
            open: BTreeMap::new(),
            left: limit,
        }
    }

    pub(in crate::engine::execution) fn push(
        &mut self,
        kind: &str,
        mut event: Value,
        size: usize,
    ) -> Result<(), Error> {
        let bad = || crate::api::invalid_response("step", "unexpected interaction event");
        let index = event["index"].as_u64().ok_or_else(bad)?;
        if kind == "step.start" {
            let native = event["step"].take();
            if !native.is_object() {
                return Err(bad());
            }
            self.hold(size)?;
            let arguments = String::new();
            self.open.insert(index, Step { native, arguments });
            return Ok(());
        }
        let delta = event["delta"].take();
        let parsed: InteractionDelta = serde_json::from_value(delta.clone()).map_err(|_| bad())?;
        // Small deltas are mostly framing, which is not kept.
        let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
        let step = self.open.get_mut(&index).ok_or_else(bad)?;
        let held = match parsed.type_.as_str() {
            "text" => {
                let piece = parsed.text.ok_or_else(bad)?;
                append(&mut step.native["content"], &piece);
                piece.len()
            }
            "thought_summary" => {
                let content = parsed.content.as_ref();
                let piece = text(content.and_then(|c| c.get("text"))).ok_or_else(bad)?;
                append(&mut step.native["summary"], &piece);
                piece.len()
            }
            "thought_signature" => {
                let signature = parsed.signature.ok_or_else(bad)?;
                let held = signature.len();
                step.native["signature"] = signature.into();
                held
            }
            "arguments_delta" => {
                let piece = text(parsed.arguments.as_ref()).ok_or_else(bad)?;
                step.arguments.push_str(&piece);
                piece.len()
            }
            "text_annotation_delta" => {
                let Some(Value::Array(added)) = delta.get("annotations").cloned() else {
                    return Err(bad());
                };
                let content = list(&mut step.native["content"]);
                if !content.last().is_some_and(|block| block["type"] == "text") {
                    content.push(json!({ "type": "text", "text": "" }));
                }
                if let Some(block) = content.last_mut() {
                    list(&mut block["annotations"]).extend(added);
                }
                size
            }
            "image" | "audio" | "video" | "document" => {
                list(&mut step.native["content"]).push(delta);
                size
            }
            _ => return Err(bad()),
        };
        self.hold(held)
    }

    fn hold(&mut self, size: usize) -> Result<(), Error> {
        self.left = self.left.checked_sub(size).ok_or(Error::Limit)?;
        Ok(())
    }

    /// The arguments of a truncated call are not complete.
    pub(in crate::engine::execution) fn finish(
        &mut self,
        truncated: bool,
    ) -> Result<Vec<Value>, Error> {
        let mut steps = Vec::new();
        for (_, mut step) in std::mem::take(&mut self.open) {
            if !step.arguments.is_empty() {
                match serde_json::from_str::<Value>(&step.arguments) {
                    Ok(arguments) if arguments.is_object() => step.native["arguments"] = arguments,
                    _ if truncated => continue,
                    _ => {
                        return Err(crate::api::invalid_response(
                            "arguments",
                            "expected a JSON object",
                        ));
                    }
                }
            }
            steps.push(step.native);
        }
        Ok(steps)
    }
}

fn list(value: &mut Value) -> &mut Vec<Value> {
    if !value.is_array() {
        *value = Value::Array(Vec::new());
    }
    value.as_array_mut().expect("an array was just stored")
}

fn append(content: &mut Value, piece: &str) {
    let content = list(content);
    if let Some(block) = content.last_mut()
        && block["type"] == "text"
        && let Value::String(text) = &mut block["text"]
    {
        text.push_str(piece);
    } else {
        content.push(json!({ "type": "text", "text": piece }));
    }
}

/// The same record always gives the same events, so that an event ID is only
/// a position.
pub(super) fn replay(mut interaction: Value, last: Option<&str>) -> Result<Bytes, Error> {
    let mut steps = interaction["steps"].take();
    if let Some(fields) = interaction.as_object_mut() {
        fields.remove("steps");
    }
    let mut created = interaction.clone();
    if let Some(fields) = created.as_object_mut() {
        for key in ["usage", "errors", "continuation_token", "service_tier"] {
            fields.remove(key);
        }
        fields.insert("status".into(), "in_progress".into());
        if let Some(at) = fields.get("created").cloned() {
            fields.insert("updated".into(), at);
        }
    }
    let mut events = vec![json!({ "event_type": "interaction.created", "interaction": created })];
    for (index, step) in list(&mut steps).drain(..).enumerate() {
        let (step, deltas) = split(step);
        events.push(json!({ "event_type": "step.start", "index": index, "step": step }));
        events.extend(
            deltas
                .into_iter()
                .map(|delta| json!({ "event_type": "step.delta", "index": index, "delta": delta })),
        );
        events.push(json!({ "event_type": "step.stop", "index": index }));
    }
    events.push(json!({ "event_type": "interaction.completed", "interaction": interaction }));

    let first = match last {
        Some(last) => {
            let last: Option<usize> = last.parse().ok().filter(|last| *last < events.len());
            last.ok_or_else(|| invalid("last_event_id", "unknown event"))? + 1
        }
        None => 0,
    };
    let mut out = String::new();
    for (index, mut event) in events.into_iter().enumerate().skip(first) {
        event["event_id"] = index.to_string().into();
        sse(&event, &mut out);
    }
    out.push_str("event: done\ndata: [DONE]\n\n");
    Ok(out.into())
}

/// Clients read most content from deltas and ignore it in the start event.
fn split(mut step: Value) -> (Value, Vec<Value>) {
    let mut deltas = Vec::new();
    match step["type"].as_str() {
        Some("model_output") => {
            for mut block in std::mem::take(list(&mut step["content"])) {
                let mut annotations = None;
                if block["type"] == "text" {
                    annotations = block.as_object_mut().and_then(|b| b.remove("annotations"));
                }
                deltas.push(block);
                if let Some(annotations) = annotations {
                    deltas.push(json!({
                        "type": "text_annotation_delta", "annotations": annotations,
                    }));
                }
            }
            step = json!({ "type": "model_output" });
        }
        Some("thought") => {
            for block in std::mem::take(list(&mut step["summary"])) {
                deltas.push(json!({ "type": "thought_summary", "content": block }));
            }
            let signature = step["signature"].take();
            if signature.is_string() {
                deltas.push(json!({ "type": "thought_signature", "signature": signature }));
            }
            step = json!({ "type": "thought" });
        }
        Some("function_call") => {
            let arguments = std::mem::replace(&mut step["arguments"], json!({}));
            deltas.push(json!({
                "type": "arguments_delta", "arguments": arguments.to_string(),
            }));
        }
        _ => {}
    }
    (step, deltas)
}

fn sse(event: &Value, out: &mut String) {
    let kind = event["event_type"].as_str().unwrap_or_default();
    // Writing to a string cannot fail.
    let _ = write!(out, "event: {kind}\ndata: {event}\n\n");
}
