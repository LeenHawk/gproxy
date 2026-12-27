//! Gemini streams partial responses. Parts of one kind continue each other until
//! another kind or a signature ends them, and the end of the body ends the response.
use super::{
    Decode,
    track::{self, Track},
};
use crate::generation::stream::native::{Context, Result, index, parse, value};
use gyrcora_ir::generation::*;
use gyrcora_protocol::gemini::{
    content::Part as NativePart, generate_content::GenerateContentResponseBody,
};
use serde_json::{Map, Value, json};

#[derive(Default)]
pub struct Decoder {
    started: bool,
    tracks: Vec<Track>,
    /// Candidate fields other than content. Later values replace earlier ones, except
    /// that sources add up.
    candidates: Vec<(usize, Map<String, Value>)>,
    /// Response fields other than candidates, merged in the same way.
    response: Map<String, Value>,
}

impl Decode for Decoder {
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let mut body: GenerateContentResponseBody = parse(data, "generateContent response")?;
        if let Some(failure) = body.error {
            for track in &mut self.tracks {
                track.release(out);
            }
            out.push(EventBody::Failed(GenerationError {
                code: failure.status.or(Some(failure.code.to_string())),
                message: failure.message,
                parameter: None,
            }));
            return Ok(());
        }
        cx.unknown("response", &body.rest);
        if !self.started {
            self.started = true;
            out.push(EventBody::Started {
                id: body.response_id.clone(),
                model: body.model_version.clone(),
            });
        }
        for mut candidate in body.candidates.take().into_iter().flatten() {
            let number = index(candidate.index.unwrap_or(0), "candidates.index")?;
            let track = track::of(&mut self.tracks, number);
            track.quotes = true;
            if let Some(logprobs) = candidate.logprobs_result.take() {
                let output = cx.decode(json!({
                    "candidates": [{
                        "index": 0, "finishReason": "STOP",
                        "content": {"role": "model", "parts": []},
                        "logprobsResult": value(&logprobs, "logprobsResult")?,
                    }],
                }))?;
                for candidate in output.candidates {
                    track.logprobs.extend(candidate.logprobs);
                }
            }
            for part in candidate
                .content
                .take()
                .and_then(|c| c.parts)
                .into_iter()
                .flatten()
            {
                part_event(track, part, out, cx)?;
            }
            let mut fields = value(&candidate, "candidates")?;
            let known = slot(&mut self.candidates, number);
            for key in ["groundingMetadata", "citationMetadata"] {
                let update = fields[key].take();
                if update.is_object() {
                    cx.hold(update.to_string().len())?;
                    gather(known.entry(key).or_insert_with(|| json!({})), update);
                }
                if let Some(fields) = fields.as_object_mut() {
                    fields.remove(key);
                }
            }
            merge(known, fields);
        }
        merge(&mut self.response, value(&body, "response")?);
        Ok(())
    }

    fn end(&mut self, out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let blocked = self
            .response
            .get("promptFeedback")
            .is_some_and(|f| f.get("blockReason").is_some());
        let finished = !self.candidates.is_empty()
            && self
                .candidates
                .iter()
                .all(|(_, c)| c.contains_key("finishReason"));
        if !finished && !(blocked && self.candidates.is_empty()) {
            for track in &mut self.tracks {
                track.release(out);
            }
            return Ok(());
        }
        let mut body = std::mem::take(&mut self.response);
        let mut candidates = Vec::new();
        for (index, mut candidate) in std::mem::take(&mut self.candidates) {
            let cited = ["groundingMetadata", "citationMetadata"]
                .iter()
                .any(|key| candidate.contains_key(*key));
            let parts = match cited {
                true => cited_parts(track::of(&mut self.tracks, index)),
                false => Vec::new(),
            };
            candidate.insert("index".into(), index.into());
            candidate.insert("content".into(), json!({"role": "model", "parts": parts}));
            candidates.push(Value::Object(candidate));
        }
        body.insert("candidates".into(), candidates.into());
        let mut output = cx.decode(Value::Object(body))?;
        // The text was only repeated to find what the sources belong to.
        for candidate in &mut output.candidates {
            let track = track::of(&mut self.tracks, candidate.index);
            let items = std::mem::take(&mut candidate.items);
            let parts = items.into_iter().flat_map(|item| match item.body {
                ItemBody::Message(message) => message.content,
                _ => Vec::new(),
            });
            let shown = track.passages.iter().filter(|p| !p.text.is_empty());
            let places: Vec<_> = shown.map(|p| track::at(&p.at)).collect();
            for (at, part) in places.iter().zip(parts) {
                for citation in part.citations {
                    track.cite(track::at(at), citation, out);
                }
            }
        }
        track::finish(output, &mut self.tracks, out);
        Ok(())
    }
}

fn part_event(
    track: &mut Track,
    mut part: NativePart,
    out: &mut Vec<EventBody>,
    cx: &mut Context,
) -> Result<()> {
    let text = part.text.take();
    let thought = part.thought.take();
    let signature = part.thought_signature.take();
    let plain = part == NativePart { .. };
    // Only text can continue in the next record. Anything else is already complete.
    let text = match text {
        Some(text) if plain => text,
        text => {
            let part = NativePart {
                text,
                thought,
                thought_signature: signature,
                ..part
            };
            cx.hold(part.text.as_ref().map_or(0, String::len))?;
            let items = cx.decode_piece(value(&part, "candidates.content.parts")?)?;
            let code = part.executable_code.and_then(|code| code.id);
            let mut id = code.or_else(|| part.code_execution_result?.id);
            for item in items {
                track.piece(id.take(), item, out, cx)?;
            }
            return Ok(());
        }
    };
    let thought = thought == Some(true);
    let signed = signature
        .map(|signature| json!({"text": text, "thought": thought, "thoughtSignature": signature}));
    cx.hold(text.len())?;
    if thought {
        track.reasoning(text, out);
    } else {
        track.text(text, Vec::new(), out);
    }
    let Some(signed) = signed else {
        return Ok(());
    };
    let items = cx.decode_piece(signed)?;
    if thought {
        track.seal = track::signature(items);
        if track.seal.is_some() {
            track.think(out);
        }
        track.close(out);
    } else if track.in_text() && track.signature.is_none() {
        let signature = items.into_iter().find_map(|item| match item.body {
            ItemBody::Message(m) => m.content.into_iter().find_map(|p| p.signature),
            _ => None,
        });
        // Sources of the text can still follow.
        track.signature = signature;
    } else {
        // The signature is a part of its own.
        for item in items {
            track.whole(item, out);
        }
    }
    Ok(())
}

fn slot(
    candidates: &mut Vec<(usize, Map<String, Value>)>,
    index: usize,
) -> &mut Map<String, Value> {
    let at = candidates.iter().position(|(i, _)| *i == index);
    let at = at.unwrap_or_else(|| {
        candidates.push((index, Map::new()));
        candidates.len() - 1
    });
    &mut candidates[at].1
}

/// The visible text at its native places. Everything else only counts.
fn cited_parts(track: &Track) -> Vec<Value> {
    let mut parts = Vec::new();
    for passage in &track.passages {
        parts.resize(passage.place.max(parts.len()), json!({}));
        parts.push(json!({"text": passage.text}));
    }
    parts
}

/// Each record holds only new sources, but supports refer to the sources of all records.
/// Some servers repeat what they sent before.
fn gather(known: &mut Value, update: Value) {
    let (Value::Object(known), Value::Object(update)) = (known, update) else {
        return;
    };
    for (key, value) in update {
        match (known.get_mut(&key), value) {
            (Some(Value::Array(known)), Value::Array(update)) => {
                let repeated = update.len() >= known.len() && update[..known.len()] == known[..];
                if repeated {
                    *known = update;
                } else if key == "groundingChunks" {
                    known.extend(update);
                } else {
                    for value in update {
                        if !known.contains(&value) {
                            known.push(value);
                        }
                    }
                }
            }
            (_, value) => {
                known.insert(key, value);
            }
        }
    }
}

/// Usage and metadata are cumulative snapshots, so present fields win.
fn merge(fields: &mut Map<String, Value>, update: Value) {
    if let Value::Object(update) = update {
        fields.extend(update);
    }
}
