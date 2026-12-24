//! Gemini streams partial responses. Parts of one kind continue each other until
//! another kind or a signature ends them, and the end of the body ends the response.
use super::{
    Decode,
    track::{self, Track},
};
use crate::generation::stream::native::{Context, Result, index, parse, value};
use gpmux_ir::generation::*;
use gpmux_protocol::gemini::{
    content::Part as NativePart, generate_content::GenerateContentResponseBody,
};
use serde_json::{Map, Value, json};

#[derive(Default)]
pub struct Decoder {
    started: bool,
    tracks: Vec<Track>,
    /// Candidate fields other than content. Later values replace earlier ones.
    candidates: Vec<(usize, Map<String, Value>)>,
    /// Response fields other than candidates, merged in the same way.
    response: Map<String, Value>,
}

impl Decode for Decoder {
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let mut body: GenerateContentResponseBody = parse(data, "generateContent response")?;
        if let Some(failure) = body.error {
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
            track.text.get_or_insert_default();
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
            merge(
                slot(&mut self.candidates, number),
                value(&candidate, "candidates")?,
            );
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
            return Ok(());
        }
        let mut body = std::mem::take(&mut self.response);
        let candidates = std::mem::take(&mut self.candidates)
            .into_iter()
            .map(|(index, mut c)| {
                c.insert("index".into(), index.into());
                c.insert("content".into(), json!({"role": "model", "parts": []}));
                Value::Object(c)
            });
        body.insert("candidates".into(), candidates.collect());
        let output = cx.decode(Value::Object(body))?;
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
            for item in cx.decode_piece(value(&part, "candidates.content.parts")?)? {
                track.item(item, out);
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
    } else if track.in_text() {
        let signature = items.into_iter().find_map(|item| match item.body {
            ItemBody::Message(m) => m.content.into_iter().find_map(|p| p.signature),
            _ => None,
        });
        let mut snapshot = track::part(Content::Text(String::new()));
        snapshot.signature = signature;
        track.close_part(Some(snapshot), out);
    } else {
        cx.report.loss(
            "thoughtSignature",
            "a signature without text has no equivalent",
        );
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

/// Usage and metadata are cumulative snapshots, so present fields win.
fn merge(fields: &mut Map<String, Value>, update: Value) {
    if let Value::Object(update) = update {
        fields.extend(update);
    }
}
