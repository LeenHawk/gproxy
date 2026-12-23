#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod capture;
#[cfg(feature = "full")]
mod codec;
mod config;
mod document;
mod record;
mod redact;

pub use capture::{BodyCapture, Format, Frame, FrameData};
#[cfg(feature = "full")]
pub use codec::{Blob, BlobData, EncodedBody, Encoder, Encoding, Error, decode, decompress};
pub use config::{CaptureConfig, SideCapture};
pub use document::{
    BlobId, Body, Content, Decoded, DecodedEvent, DecodedPart, Document, Event, Extracted, Lane,
    Media, MediaAt, MediaEncoding, Part, Payload, Ref, Step, Template, Text,
};
pub use record::{
    Attempt, BodyInfo, BodyState, Direction, ErrorInfo, Exchange, HttpExchange, Identity, Outcome,
    Record, Scope, Side,
};
pub use redact::{Headers, REDACTED, Redacted, Redactor, WITHHELD};
