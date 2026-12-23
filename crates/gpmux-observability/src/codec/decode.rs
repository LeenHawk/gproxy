use super::Error;
use crate::{
    BlobId, Body, Content, Decoded, DecodedEvent, DecodedPart, Document, Extracted, Lane, Media,
    MediaAt, MediaEncoding, Payload, Step, Template, Text,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::Value;
use std::collections::HashMap;

/// Rebuild a body from its decompressed blobs. Media whose bytes are among
/// them is written back into the JSON, other media is only listed.
pub fn decode(root: BlobId, blobs: &HashMap<BlobId, Vec<u8>>) -> Result<Body, Error> {
    let mut decoder = Decoder {
        blobs,
        media: Vec::new(),
        lanes: Vec::new(),
        entry: 0,
    };
    let document: Document = serde_json::from_slice(decoder.blob(root)?)?;
    let content = match document {
        Document::Single(payload) => Content::Single(decoder.payload(payload)?),
        Document::Events { lanes, events } => {
            decoder.lanes = lanes
                .into_iter()
                .map(|lane| decoder.lane(lane))
                .collect::<Result<_, _>>()?;
            let mut decoded = Vec::with_capacity(events.len());
            for (entry, event) in events.into_iter().enumerate() {
                decoder.entry = entry;
                decoded.push(DecodedEvent {
                    turn: event.turn,
                    sequence: event.sequence,
                    at_ms: event.at_ms,
                    name: event.name,
                    data: decoder.payload(event.data)?,
                });
            }
            Content::Events(decoded)
        }
        Document::Multipart(parts) => {
            let mut decoded = Vec::with_capacity(parts.len());
            for (entry, part) in parts.into_iter().enumerate() {
                decoder.entry = entry;
                decoded.push(DecodedPart {
                    name: part.name,
                    file_name: part.file_name,
                    data: decoder.payload(part.data)?,
                });
            }
            Content::Multipart(decoded)
        }
    };
    Ok(Body {
        content,
        media: decoder.media,
    })
}

struct Decoder<'a> {
    blobs: &'a HashMap<BlobId, Vec<u8>>,
    media: Vec<MediaAt>,
    lanes: Vec<Loaded<'a>>,
    entry: usize,
}

/// A lane and how much of it earlier events consumed.
enum Loaded<'a> {
    Text(String, usize),
    Media {
        media: Media,
        bytes: Option<&'a [u8]>,
        used: usize,
        listed: bool,
    },
}

impl<'a> Decoder<'a> {
    fn blob(&self, id: BlobId) -> Result<&'a [u8], Error> {
        let bytes = self.blobs.get(&id).ok_or(Error::MissingBlob(id))?;
        Ok(bytes)
    }

    fn text(&self, text: &Text) -> Result<String, Error> {
        let mut bytes = Vec::new();
        for id in &text.0 {
            bytes.extend_from_slice(self.blob(*id)?);
        }
        String::from_utf8(bytes).map_err(|_| Error::InvalidManifest)
    }

    fn lane(&self, lane: Lane) -> Result<Loaded<'a>, Error> {
        Ok(match lane {
            Lane::Text(text) => Loaded::Text(self.text(&text)?, 0),
            Lane::Media(media) => Loaded::Media {
                bytes: self.blobs.get(&media.id).map(Vec::as_slice),
                media,
                used: 0,
                listed: false,
            },
        })
    }

    fn payload(&mut self, payload: Payload) -> Result<Decoded, Error> {
        Ok(match payload {
            Payload::Json(template) => Decoded::Json(self.template(template, &[])?),
            Payload::Text(text) => Decoded::Text(self.text(&text)?),
            Payload::Media(media) => {
                self.list(Vec::new(), media);
                Decoded::Media
            }
            Payload::Close { code, reason } => Decoded::Close { code, reason },
            Payload::Withheld { size } => Decoded::Withheld { size },
        })
    }

    fn list(&mut self, path: Vec<Step>, media: Media) {
        self.media.push(MediaAt {
            entry: self.entry,
            path,
            media,
        });
    }

    /// `parent` is the position of the template in the whole document.
    fn template(&mut self, template: Template, parent: &[Step]) -> Result<Value, Error> {
        let mut value = template.meta;
        for reference in template.refs {
            let path = [parent, &reference.path].concat();
            let extracted: Value = match reference.value {
                Extracted::Text(text) => self.text(&text)?.into(),
                Extracted::Media(media) => {
                    let bytes = self.blobs.get(&media.id);
                    let text = bytes.map(|bytes| write(&media, bytes));
                    self.list(path, media);
                    text.into()
                }
                Extracted::Item(id) => self.item(id, &path)?,
                Extracted::Items(pages) => self.items(&pages, path)?,
                Extracted::Slice { lane, len } => self.slice(lane, len, path)?,
            };
            *locate(&mut value, &reference.path).ok_or(Error::InvalidManifest)? = extracted;
        }
        Ok(value)
    }

    fn item(&mut self, id: BlobId, path: &[Step]) -> Result<Value, Error> {
        let template = serde_json::from_slice(self.blob(id)?)?;
        self.template(template, path)
    }

    fn items(&mut self, pages: &[BlobId], mut path: Vec<Step>) -> Result<Value, Error> {
        let mut items = Vec::new();
        for page in pages {
            let (ids, rest) = self.blob(*page)?.as_chunks::<32>();
            if !rest.is_empty() {
                return Err(Error::InvalidManifest);
            }
            for id in ids {
                path.push(Step::Index(items.len()));
                items.push(self.item(BlobId(*id), &path)?);
                path.pop();
            }
        }
        Ok(Value::Array(items))
    }

    fn slice(&mut self, lane: usize, len: usize, path: Vec<Step>) -> Result<Value, Error> {
        match self.lanes.get_mut(lane).ok_or(Error::InvalidManifest)? {
            Loaded::Text(text, used) => {
                let piece = text.get(*used..*used + len).ok_or(Error::InvalidManifest)?;
                *used += len;
                Ok(piece.into())
            }
            Loaded::Media {
                media,
                bytes,
                used,
                listed,
            } => {
                let piece = match bytes {
                    Some(bytes) => {
                        let piece = bytes
                            .get(*used..*used + len)
                            .ok_or(Error::InvalidManifest)?;
                        *used += len;
                        Some(write(media, piece))
                    }
                    None => None,
                };
                // One item for the whole lane, at its first delta.
                if !std::mem::replace(listed, true) {
                    let media = media.clone();
                    self.list(path, media);
                }
                Ok(piece.into())
            }
        }
    }
}

fn locate<'v>(value: &'v mut Value, path: &[Step]) -> Option<&'v mut Value> {
    path.iter().try_fold(value, |value, step| match step {
        Step::Index(index) => value.get_mut(*index),
        Step::Key(key) => value.get_mut(key),
    })
}

fn write(media: &Media, bytes: &[u8]) -> String {
    let mut text = media.prefix.clone();
    let engine = match media.encoding {
        MediaEncoding::Base64 | MediaEncoding::Binary => &STANDARD,
        MediaEncoding::Base64NoPad => &STANDARD_NO_PAD,
        MediaEncoding::Base64Url => &URL_SAFE,
        MediaEncoding::Base64UrlNoPad => &URL_SAFE_NO_PAD,
    };
    engine.encode_string(bytes, &mut text);
    text
}
