use super::{
    Blobs,
    extract::{self, Lanes},
    lines::{Lines, Sse},
};
use crate::{BodyCapture, Document, Event, Format, FrameData, Payload, Redactor};
use serde_json::Value;

/// None if nothing was captured.
pub(super) fn document(
    redactor: &Redactor,
    blobs: &mut Blobs,
    capture: &BodyCapture,
) -> Option<Document> {
    let mut lanes = Lanes::default();
    let mut events = Vec::new();
    let mut add = |sequence, at_ms, name: Option<String>, text: &str| {
        events.push(Event {
            turn: None,
            sequence,
            at_ms,
            name: name.map(|v| redactor.text(&v).to_string()),
            data: payload(redactor, blobs, &mut lanes, text),
        });
    };
    match capture.format {
        Format::Sse => {
            let mut lines = Lines::default();
            let mut sse = Sse::default();
            // The last event may lack its blank line.
            for (sequence, at_ms, bytes) in data(capture).chain(last(capture, b"\n\n")) {
                lines.push(bytes, |line| {
                    if let Some((name, text)) = sse.line(line) {
                        add(sequence, at_ms, name, &text);
                    }
                });
            }
        }
        Format::JsonLines => {
            let mut lines = Lines::default();
            for (sequence, at_ms, bytes) in data(capture).chain(last(capture, b"\n")) {
                lines.push(bytes, |line| {
                    if !line.trim_ascii().is_empty() {
                        add(sequence, at_ms, None, &String::from_utf8_lossy(line));
                    }
                });
            }
        }
        _ => {
            for frame in &capture.frames {
                let data = match &frame.data {
                    FrameData::Data(bytes) => {
                        payload(redactor, blobs, &mut lanes, &String::from_utf8_lossy(bytes))
                    }
                    FrameData::Binary(bytes) => Payload::Media(blobs.binary(bytes.to_vec(), None)),
                    FrameData::Close { code, reason } => Payload::Close {
                        code: *code,
                        reason: redactor.text(reason).to_string(),
                    },
                };
                events.push(Event {
                    turn: frame.turn,
                    sequence: frame.sequence,
                    at_ms: frame.at_ms,
                    name: None,
                    data,
                });
            }
        }
    }
    if events.is_empty() {
        return None;
    }
    let lanes = lanes.finish(redactor, blobs, &mut events);
    Some(Document::Events { lanes, events })
}

fn data(capture: &BodyCapture) -> impl Iterator<Item = (u64, i64, &[u8])> {
    capture.frames.iter().filter_map(|frame| match &frame.data {
        FrameData::Data(bytes) => Some((frame.sequence, frame.at_ms, bytes.as_ref())),
        _ => None,
    })
}

fn last<'a>(capture: &BodyCapture, end: &'a [u8]) -> Option<(u64, i64, &'a [u8])> {
    let frame = capture.frames.last()?;
    Some((frame.sequence, frame.at_ms, end))
}

fn payload(redactor: &Redactor, blobs: &mut Blobs, lanes: &mut Lanes, text: &str) -> Payload {
    if text.is_empty() || text == "[DONE]" {
        return Payload::Text(blobs.text(text));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            if value.get("type").and_then(Value::as_str) == Some("response.created") {
                lanes.next_response();
            }
            redactor.json(&mut value);
            Payload::Json(extract::event(blobs, lanes, value))
        }
        Err(_) => Payload::Withheld {
            size: text.len() as u64,
        },
    }
}
