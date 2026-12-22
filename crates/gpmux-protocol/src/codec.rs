//! One implementation per dialect, N rather than N×N.
//!
//! Operations are grouped into families, each with a trait of its own. A new
//! family (images, embeddings) is a new trait and a new field on
//! [`Protocol`]; existing traits and dialects are not touched.

use crate::{Dialect, Usage, UsageReader, WireRequest, WireResponse, ir};
use bytes::{Bytes, BytesMut};
use http::StatusCode;

/// Everything known about one dialect. `None`: the dialect has no such family.
pub struct Protocol {
    pub dialect: Dialect,
    pub generate: Option<&'static dyn GenerateCodec>,
    pub models: Option<&'static dyn ModelsCodec>,
    pub errors: &'static dyn ErrorCodec,
}

/// A converted value and what the conversion could not carry over.
#[derive(Debug)]
pub struct Converted<T> {
    pub value: T,
    pub losses: Vec<Loss>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    /// Field path in the message being read or written, e.g. `tools[2].strict`.
    pub path: String,
    pub kind: LossKind,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossKind {
    /// The target has no way to say it.
    Unsupported,
    /// Said with a different meaning, such as a token budget as an effort level.
    Approximated,
    /// The target could say it; the codec does not yet.
    Unimplemented,
    /// The target requires a field the client did not send. The only case in
    /// which a codec may invent a value.
    Supplied,
}

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("invalid {dialect:?} message: {message}")]
    Invalid { dialect: Dialect, message: String },
    /// The request refers to an earlier response the target cannot look up.
    /// Never dropped silently: the model would answer without its history.
    #[error("previous response {0} has to be expanded first")]
    NeedsHistory(String),
}

/// What routing needs, read without decoding the whole request. In Gemini
/// both facts are in the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHead {
    pub model: String,
    pub stream: bool,
}

/// Generate, StreamGenerate and CountTokens: they share one request.
pub trait GenerateCodec: Send + Sync {
    fn head(&self, request: &WireRequest) -> Result<RequestHead, CodecError>;
    /// Point an otherwise unchanged request at another model.
    fn set_model(&self, request: &mut WireRequest, model: &str) -> Result<(), CodecError>;
    fn usage_reader(&self, stream: bool) -> Box<dyn UsageReader>;

    fn decode_request(&self, request: &WireRequest) -> Result<Converted<ir::Request>, CodecError>;
    fn encode_request(
        &self,
        request: &ir::Request,
        purpose: Purpose,
    ) -> Result<Converted<WireRequest>, CodecError>;

    fn decode_response(&self, body: &[u8]) -> Result<Converted<ir::Response>, CodecError>;
    fn encode_response(&self, response: &ir::Response) -> Result<Converted<Bytes>, CodecError>;

    fn stream_decoder(&self) -> Box<dyn StreamDecoder>;
    fn stream_encoder(&self) -> Box<dyn StreamEncoder>;

    fn decode_count(&self, body: &[u8]) -> Result<u64, CodecError>;
    fn encode_count(&self, tokens: u64) -> Bytes;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Generate,
    Stream,
    Count,
}

/// Transport bytes to events. Keeps partial records between calls.
pub trait StreamDecoder: Send {
    fn push(&mut self, chunk: &[u8], events: &mut Vec<ir::Event>) -> Result<(), CodecError>;
    /// The upstream body ended. An answer without its terminal event is an
    /// `ir::Event::Error`, never an invented normal stop.
    fn finish(&mut self, events: &mut Vec<ir::Event>) -> Result<(), CodecError>;
    fn losses(&mut self) -> Vec<Loss>;
}

/// Events to framed bytes, terminal marker included.
pub trait StreamEncoder: Send {
    fn push(&mut self, event: ir::Event, out: &mut BytesMut) -> Result<(), CodecError>;
    fn finish(&mut self, out: &mut BytesMut) -> Result<(), CodecError>;
    fn losses(&mut self) -> Vec<Loss>;
}

pub trait ModelsCodec: Send + Sync {
    fn encode_request(&self) -> WireRequest;
    fn decode(&self, body: &[u8]) -> Result<Vec<ir::Model>, CodecError>;
    fn encode(&self, models: &[ir::Model]) -> Bytes;
}

/// Also how the gateway words its own errors to a client.
pub trait ErrorCodec: Send + Sync {
    fn decode(&self, status: StatusCode, body: &[u8]) -> ir::Error;
    fn encode(&self, error: &ir::Error) -> WireResponse<Bytes>;
}

/// Fold a stream's usage events into one reading; later counters win.
pub fn merge_usage(total: &mut Usage, next: Usage) {
    let Usage {
        input,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        output,
        reasoning,
    } = next;
    total.input = input.or(total.input);
    total.cache_read = cache_read.or(total.cache_read);
    total.cache_write_5m = cache_write_5m.or(total.cache_write_5m);
    total.cache_write_1h = cache_write_1h.or(total.cache_write_1h);
    total.output = output.or(total.output);
    total.reasoning = reasoning.or(total.reasoning);
}
