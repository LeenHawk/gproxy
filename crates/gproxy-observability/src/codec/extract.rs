use super::Blobs;
use crate::{
    BlobId, Extracted, Lane, MediaEncoding, Payload, Redactor, Ref, Step, Template,
    redact::data_url,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Top-level fields that carry prompts, tools and output.
const CONTENT: &[&str] = &[
    "candidates",
    "choices",
    "content",
    "contents",
    "data",
    "embedding",
    "embeddings",
    "input",
    "instructions",
    "messages",
    "output",
    "prompt",
    "system",
    "systemInstruction",
    "system_instruction",
    "tools",
];

/// Objects that wrap a request or response, for example in Responses events
/// and batch files.
const ENVELOPES: &[&str] = &["body", "message", "request", "response"];

/// Strings that a stream delivers in pieces.
const DELTAS: &[&str] = &[
    "arguments",
    "content",
    "delta",
    "input",
    "partial_json",
    "reasoning",
    "reasoning_content",
    "refusal",
    "signature",
    "summary",
    "text",
    "thinking",
    "transcript",
];

/// Fields that tell the outputs of a stream apart, besides the event type.
/// Item IDs are left out, because some providers change them in every event.
const LANE_FIELDS: &[&str] = &[
    "index",
    "output_index",
    "content_index",
    "summary_index",
    "thought",
    "response_id",
];

/// Shorter strings stay in the item that contains them.
const MIN_TEXT: usize = 256;

pub(super) fn document(blobs: &mut Blobs, value: Value) -> Template {
    template(blobs, None, value, true)
}

pub(super) fn event(blobs: &mut Blobs, lanes: &mut Lanes, value: Value) -> Template {
    template(blobs, Some(lanes), value, true)
}

fn template(blobs: &mut Blobs, lanes: Option<&mut Lanes>, mut meta: Value, root: bool) -> Template {
    let mut walk = Walk {
        blobs,
        lanes,
        path: Vec::new(),
        refs: Vec::new(),
    };
    if let Value::String(text) = &meta {
        if text.len() >= MIN_TEXT {
            let text = walk.blobs.text(text);
            walk.extract(&mut meta, Extracted::Text(text));
        }
    } else {
        walk.visit(
            &mut meta,
            Position {
                root,
                ..Position::default()
            },
        );
    }
    let refs = walk.refs;
    Template { meta, refs }
}

struct Walk<'a, 'b> {
    blobs: &'a mut Blobs<'b>,
    lanes: Option<&'a mut Lanes>,
    path: Vec<Step>,
    refs: Vec<Ref>,
}

#[derive(Clone, Default)]
struct Position {
    /// Fields listed in `CONTENT` are extracted here.
    root: bool,
    /// Strings here are pieces of a longer output.
    delta: bool,
    /// The output that the pieces belong to.
    lane: String,
}

impl Walk<'_, '_> {
    fn visit(&mut self, value: &mut Value, position: Position) {
        match value {
            Value::Object(map) => self.object(map, position),
            Value::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    self.path.push(Step::Index(index));
                    match item {
                        Value::String(text) => {
                            if let Some(extracted) = self.string("", text, false, None, None) {
                                self.extract(item, extracted);
                            }
                        }
                        _ => {
                            let mut position = position.clone();
                            if self.lanes.is_some() && item.get("index").is_none() {
                                position.lane += &format!("{index};");
                            }
                            self.visit(item, position);
                        }
                    }
                    self.path.pop();
                }
            }
            _ => {}
        }
    }

    fn object(&mut self, map: &mut Map<String, Value>, position: Position) {
        let streaming = self.lanes.is_some();
        let mut lane = position.lane;
        if streaming {
            let event_type = position.root.then_some(&"type");
            for field in event_type.into_iter().chain(LANE_FIELDS) {
                if let Some(value) = map.get(*field).filter(|v| !v.is_object() && !v.is_array()) {
                    lane += &format!("{field}={value};");
                }
            }
        }
        let owned = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| map.get(*key)?.as_str())
                .map(str::to_owned)
        };
        let kind = owned(&["type"]);
        let mime = owned(&["media_type", "mimeType", "mime_type"]);
        for (key, child) in map.iter_mut() {
            self.path.push(Step::Key(key.clone()));
            let delta = streaming
                && (position.delta || matches!(key.as_str(), "delta" | "candidates" | "choices"));
            let content = position.root && !delta && CONTENT.contains(&key.as_str());
            match child {
                Value::Null | Value::Bool(_) | Value::Number(_) => {}
                Value::String(text) => {
                    let piece = match key.as_str() {
                        "audio" => streaming,
                        "data" => delta && self.within_audio(),
                        key => delta && DELTAS.contains(&key),
                    };
                    let lane = piece.then(|| format!("{lane}{key}"));
                    let extracted = self.string(key, text, content, lane, Some((&kind, &mime)));
                    if let Some(extracted) = extracted {
                        self.extract(child, extracted);
                    }
                }
                _ if content => {
                    let extracted = self.content(child.take());
                    self.extract(child, extracted);
                }
                _ => {
                    let position = Position {
                        root: position.root && ENVELOPES.contains(&key.as_str()),
                        delta,
                        lane: if streaming {
                            format!("{lane}{key}/")
                        } else {
                            String::new()
                        },
                    };
                    self.visit(child, position);
                }
            }
            self.path.pop();
        }
    }

    fn extract(&mut self, value: &mut Value, extracted: Extracted) {
        *value = Value::Null;
        self.refs.push(Ref {
            path: self.path.clone(),
            value: extracted,
        });
    }

    fn content(&mut self, value: Value) -> Extracted {
        match value {
            Value::Array(items) if items.iter().all(Value::is_object) => {
                let ids: Vec<BlobId> = items.into_iter().map(|item| self.item(item)).collect();
                Extracted::Items(self.blobs.pages(&ids))
            }
            value => Extracted::Item(self.item(value)),
        }
    }

    fn item(&mut self, value: Value) -> BlobId {
        let template = template(self.blobs, None, value, false);
        self.blobs.item(&template)
    }

    fn string(
        &mut self,
        key: &str,
        text: &str,
        content: bool,
        lane: Option<String>,
        siblings: Option<(&Option<String>, &Option<String>)>,
    ) -> Option<Extracted> {
        if let Some(media) = self.media(key, text, siblings) {
            if let (Some(lane), Some(lanes)) = (lane, &mut self.lanes) {
                return Some(lanes.media(lane, media));
            }
            let media = self
                .blobs
                .media(media.bytes, media.mime, media.encoding, media.prefix);
            return Some(Extracted::Media(media));
        }
        if let (Some(lane), Some(lanes)) = (lane, &mut self.lanes) {
            return Some(lanes.text(lane, text));
        }
        (content || text.len() >= MIN_TEXT).then(|| Extracted::Text(self.blobs.text(text)))
    }

    fn media(
        &self,
        key: &str,
        text: &str,
        siblings: Option<(&Option<String>, &Option<String>)>,
    ) -> Option<Inline> {
        if let Some((parameters, data)) = data_url(text) {
            let (bytes, encoding) = decode(data)?;
            let mime = parameters.split(';').next().filter(|m| !m.is_empty());
            return Some(Inline {
                bytes,
                mime: mime.map(str::to_owned),
                encoding,
                prefix: text[..text.len() - data.len()].to_owned(),
            });
        }
        let (kind, mime) = siblings?;
        let kind = kind.as_deref().unwrap_or_default();
        let binary = match key {
            "b64_json" | "bytesBase64Encoded" | "file_data" | "partial_image_b64" => true,
            // Claude uses the same shape for plain text documents.
            "data" => kind != "text" && (kind == "base64" || mime.is_some() || self.within_audio()),
            "result" => kind == "image_generation_call",
            "audio" => kind.contains("audio"),
            "delta" => kind.ends_with("audio.delta"),
            _ => false,
        };
        if !binary || text.is_empty() {
            return None;
        }
        let (bytes, encoding) = decode(text)?;
        Some(Inline {
            bytes,
            mime: mime.clone(),
            encoding,
            prefix: String::new(),
        })
    }

    /// Whether the current field belongs to an `audio` or `input_audio` object.
    fn within_audio(&self) -> bool {
        let parent = self
            .path
            .len()
            .checked_sub(2)
            .map(|index| &self.path[index]);
        matches!(parent, Some(Step::Key(key)) if key == "audio" || key == "input_audio")
    }
}

/// Every engine only accepts what it would write itself, so the original
/// string can be rebuilt from the bytes.
fn decode(text: &str) -> Option<(Vec<u8>, MediaEncoding)> {
    [
        (&STANDARD, MediaEncoding::Base64),
        (&STANDARD_NO_PAD, MediaEncoding::Base64NoPad),
        (&URL_SAFE, MediaEncoding::Base64Url),
        (&URL_SAFE_NO_PAD, MediaEncoding::Base64UrlNoPad),
    ]
    .into_iter()
    .find_map(|(engine, encoding)| Some((engine.decode(text).ok()?, encoding)))
}

struct Inline {
    bytes: Vec<u8>,
    mime: Option<String>,
    encoding: MediaEncoding,
    prefix: String,
}

/// Joins the deltas of a stream. The result equals the text that a later
/// request repeats, so both share their chunks.
#[derive(Default)]
pub(super) struct Lanes {
    index: HashMap<String, usize>,
    lanes: Vec<Pending>,
}

enum Pending {
    Text { text: String, arguments: bool },
    Media(Inline),
}

impl Lanes {
    /// A connection can carry several responses that number their outputs alike.
    pub(super) fn next_response(&mut self) {
        self.index.retain(|lane, _| lane.contains("response_id="));
    }

    fn text(&mut self, lane: String, piece: &str) -> Extracted {
        let arguments = is_arguments(&lane);
        let index = self.lane(format!("{lane}:text"), || Pending::Text {
            text: String::new(),
            arguments,
        });
        if let Pending::Text { text, .. } = &mut self.lanes[index] {
            text.push_str(piece);
        }
        Extracted::Slice {
            lane: index,
            len: piece.len(),
        }
    }

    fn media(&mut self, lane: String, media: Inline) -> Extracted {
        let Inline {
            bytes: piece,
            mime,
            encoding,
            prefix,
        } = media;
        let index = self.lane(format!("{lane}:{encoding:?}:{mime:?}:{prefix}"), || {
            Pending::Media(Inline {
                bytes: Vec::new(),
                mime,
                encoding,
                prefix,
            })
        });
        if let Pending::Media(joined) = &mut self.lanes[index] {
            joined.bytes.extend_from_slice(&piece);
        }
        Extracted::Slice {
            lane: index,
            len: piece.len(),
        }
    }

    fn lane(&mut self, key: String, new: impl FnOnce() -> Pending) -> usize {
        *self.index.entry(key).or_insert_with(|| {
            self.lanes.push(new());
            self.lanes.len() - 1
        })
    }

    /// Redact and store the joined deltas. Where that changes a text, its first
    /// delta takes all of it, because the old boundaries no longer apply.
    pub(super) fn finish(
        self,
        redactor: &Redactor,
        blobs: &mut Blobs,
        events: &mut [crate::Event],
    ) -> Vec<Lane> {
        let mut moved = HashMap::new();
        let mut finished = Vec::new();
        for (index, lane) in self.lanes.into_iter().enumerate() {
            finished.push(match lane {
                Pending::Text {
                    mut text,
                    arguments,
                } => {
                    if redactor.string(&mut text, arguments) {
                        moved.insert(index, text.len());
                    }
                    Lane::Text(blobs.text(&text))
                }
                Pending::Media(media) => {
                    Lane::Media(blobs.media(media.bytes, media.mime, media.encoding, media.prefix))
                }
            });
        }
        for event in events {
            let Payload::Json(template) = &mut event.data else {
                continue;
            };
            for reference in &mut template.refs {
                if let Extracted::Slice { lane, len } = &mut reference.value
                    && let Some(rest) = moved.get_mut(&*lane)
                {
                    *len = std::mem::take(rest);
                }
            }
        }
        finished
    }
}

fn is_arguments(lane: &str) -> bool {
    lane.ends_with("arguments")
        || lane.ends_with("partial_json")
        || lane.contains("_arguments.delta\"")
}
