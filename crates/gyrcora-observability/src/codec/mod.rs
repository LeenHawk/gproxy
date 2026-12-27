mod decode;
mod extract;
mod lines;
mod multipart;
mod stream;

pub use decode::decode;

use crate::{
    BlobId, BodyCapture, BodyInfo, BodyState, Document, Format, FrameData, Media, MediaEncoding,
    Payload, Redactor, Scope, Template, Text,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("blob {0} is missing")]
    MissingBlob(BlobId),
    #[error("invalid manifest")]
    InvalidManifest,
    #[error("invalid manifest")]
    Json(#[from] serde_json::Error),
    #[error("cannot decompress a blob")]
    Decompress(#[source] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Raw,
    Zstd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobData {
    /// Text and manifests, for the database.
    Inline { encoding: Encoding, bytes: Vec<u8> },
    /// Media, for the object store.
    Media(Vec<u8>),
}

/// Immutable content. An ID determines the content and the children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub raw_size: u64,
    pub data: BlobData,
    pub children: BTreeSet<BlobId>,
}

/// A body ready to be stored. Every child of a blob is in `blobs` as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedBody {
    pub segment: u64,
    scope: Scope,
    pub info: BodyInfo,
    /// None for an empty or withheld body.
    root: Option<BlobId>,
    blobs: BTreeMap<BlobId, Blob>,
}

impl EncodedBody {
    /// Preserve the segment number and wire size if a media upload fails.
    pub fn without_content(&self) -> Self {
        Self {
            segment: self.segment,
            scope: self.scope.clone(),
            info: BodyInfo {
                state: BodyState::Partial,
                ..self.info.clone()
            },
            root: None,
            blobs: BTreeMap::new(),
        }
    }

    pub fn root(&self) -> Option<BlobId> {
        self.root
    }

    pub fn blobs(&self) -> &BTreeMap<BlobId, Blob> {
        &self.blobs
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }
}

/// Redacts and splits bodies. This is CPU-bound work for a blocking thread.
pub struct Encoder {
    scope: Scope,
    key: [u8; 32],
    redactor: Redactor,
}

impl Encoder {
    pub fn new(scope: &Scope, redactor: Redactor) -> Self {
        let (kind, id) = match scope {
            Scope::Member(id) => ("member", id),
            Scope::Grant(id) => ("grant", id),
            Scope::Key(id) => ("key", id),
            Scope::User(id) => ("user", id),
            Scope::Record(id) => ("record", id),
        };
        Self {
            scope: scope.clone(),
            key: blake3::derive_key("gyrcora log scope v1", format!("{kind}:{id}").as_bytes()),
            redactor,
        }
    }

    pub fn encode(&self, capture: &BodyCapture) -> EncodedBody {
        let mut blobs = Blobs {
            key: &self.key,
            map: BTreeMap::new(),
        };
        let document = match capture.format {
            Format::Sse | Format::JsonLines | Format::WebSocket => {
                stream::document(&self.redactor, &mut blobs, capture)
            }
            _ => self.document(&mut blobs, capture),
        };
        let state = match document {
            _ if capture.partial => BodyState::Partial,
            Some(Document::Single(Payload::Withheld { .. })) => BodyState::Withheld,
            _ => BodyState::Complete,
        };
        let root = match document {
            Some(Document::Single(Payload::Withheld { .. })) | None => {
                // A malformed multipart tail invalidates any parts already extracted.
                blobs.map.clear();
                None
            }
            Some(document) => Some(blobs.json(Kind::Document, &document, document.children())),
        };
        EncodedBody {
            segment: capture.segment,
            scope: self.scope.clone(),
            info: BodyInfo {
                direction: capture.direction,
                turn: capture.turn,
                state,
                size: capture.size,
            },
            root,
            blobs: blobs.map,
        }
    }

    /// None if the body is empty.
    fn document(&self, blobs: &mut Blobs, capture: &BodyCapture) -> Option<Document> {
        if capture.size == 0 {
            return None;
        }
        let mut bytes = Vec::new();
        for frame in &capture.frames {
            if let FrameData::Data(data) | FrameData::Binary(data) = &frame.data {
                bytes.extend_from_slice(data);
            }
        }
        let payload = match &capture.format {
            Format::Multipart { boundary } if !capture.partial => {
                if let Some(parts) = multipart::parts(&self.redactor, blobs, &bytes, boundary) {
                    return Some(Document::Multipart(parts));
                }
                None
            }
            Format::Media { mime } if !capture.partial => {
                Some(Payload::Media(blobs.binary(bytes, mime.clone())))
            }
            // Errors are often JSON with a text content type.
            Format::Text => json(&self.redactor, blobs, &bytes).or_else(|| {
                let mut text = String::from_utf8(bytes).ok()?;
                if text.trim_start().starts_with(['{', '[']) {
                    return None;
                }
                self.redactor.string(&mut text, false);
                Some(Payload::Text(blobs.text(&text)))
            }),
            Format::Json => json(&self.redactor, blobs, &bytes),
            _ => None,
        };
        Some(Document::Single(
            payload.unwrap_or(Payload::Withheld { size: capture.size }),
        ))
    }
}

fn json(redactor: &Redactor, blobs: &mut Blobs, bytes: &[u8]) -> Option<Payload> {
    let mut value: Value = serde_json::from_slice(bytes).ok()?;
    redactor.json(&mut value);
    Some(Payload::Json(extract::document(blobs, value)))
}

pub fn decompress(encoding: Encoding, bytes: Vec<u8>) -> Result<Vec<u8>, Error> {
    match encoding {
        Encoding::Raw => Ok(bytes),
        Encoding::Zstd => zstd::decode_all(bytes.as_slice()).map_err(Error::Decompress),
    }
}

/// Part of the hashed content. It keeps text that looks like a manifest from
/// taking the ID of that manifest, which has children.
#[derive(Clone, Copy)]
enum Kind {
    Text = 0,
    Item = 1,
    Page = 2,
    Document = 3,
    Media = 4,
}

const LEVEL: i32 = 3;
/// Smaller blobs do not gain enough to pay for the frame.
const MIN_COMPRESSED: usize = 128;
const MAX_PAGE: usize = 256;

struct Blobs<'a> {
    key: &'a [u8; 32],
    map: BTreeMap<BlobId, Blob>,
}

impl Blobs<'_> {
    fn put(&mut self, kind: Kind, bytes: Vec<u8>, children: BTreeSet<BlobId>) -> BlobId {
        let mut hasher = blake3::Hasher::new_keyed(self.key);
        hasher.update(&[kind as u8]).update(&bytes);
        let id = BlobId(hasher.finalize().into());
        self.map.entry(id).or_insert_with(|| Blob {
            raw_size: bytes.len() as u64,
            data: match kind {
                Kind::Media => BlobData::Media(bytes),
                _ => compress(bytes),
            },
            children,
        });
        id
    }

    fn json(
        &mut self,
        kind: Kind,
        value: &impl serde::Serialize,
        children: BTreeSet<BlobId>,
    ) -> BlobId {
        let bytes = serde_json::to_vec(value).expect("manifests have string keys");
        self.put(kind, bytes, children)
    }

    fn text(&mut self, text: &str) -> Text {
        let bytes = text.as_bytes();
        let chunks = fastcdc::v2020::FastCDC::new(bytes, 2 * 1024, 8 * 1024, 32 * 1024);
        Text(
            chunks
                .map(|chunk| {
                    let bytes = &bytes[chunk.offset..chunk.offset + chunk.length];
                    self.put(Kind::Text, bytes.to_vec(), BTreeSet::new())
                })
                .collect(),
        )
    }

    fn item(&mut self, template: &Template) -> BlobId {
        self.json(Kind::Item, template, template.children())
    }

    /// Group items so that a growing list repeats all but its last pages.
    /// Page ends depend on the items alone, one in 32 on average.
    fn pages(&mut self, items: &[BlobId]) -> Vec<BlobId> {
        items
            .split_inclusive(|id| id.0[0] < 8)
            .flat_map(|page| page.chunks(MAX_PAGE))
            .map(|page| {
                let bytes = page.iter().flat_map(|id| id.0).collect();
                self.put(Kind::Page, bytes, page.iter().copied().collect())
            })
            .collect()
    }

    fn media(
        &mut self,
        bytes: Vec<u8>,
        mime: Option<String>,
        encoding: MediaEncoding,
        prefix: String,
    ) -> Media {
        Media {
            size: bytes.len() as u64,
            id: self.put(Kind::Media, bytes, BTreeSet::new()),
            mime,
            encoding,
            prefix,
        }
    }

    fn binary(&mut self, bytes: Vec<u8>, mime: Option<String>) -> Media {
        self.media(bytes, mime, MediaEncoding::Binary, String::new())
    }
}

fn compress(bytes: Vec<u8>) -> BlobData {
    if bytes.len() >= MIN_COMPRESSED
        && let Ok(compressed) = zstd::bulk::compress(&bytes, LEVEL)
        && compressed.len() < bytes.len()
    {
        return BlobData::Inline {
            encoding: Encoding::Zstd,
            bytes: compressed,
        };
    }
    BlobData::Inline {
        encoding: Encoding::Raw,
        bytes,
    }
}
