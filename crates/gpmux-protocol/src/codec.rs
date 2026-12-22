use crate::{Dialect, Meter, WireRequest, WireResponse, ir};
use bytes::{Bytes, BytesMut};
use http::StatusCode;

pub struct Protocol {
    pub dialect: Dialect,
    pub generate: Option<&'static dyn GenerateCodec>,
    pub models: Option<&'static dyn ModelsCodec>,
    pub errors: &'static dyn ErrorCodec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Generate,
    Stream,
    Count,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHead {
    pub model: String,
    pub stream: bool,
    pub previous: Option<ir::Previous>,
}

pub trait GenerateCodec: Send + Sync {
    fn head(&self, request: &WireRequest) -> Result<RequestHead, CodecError>;
    fn set_model(&self, request: &mut WireRequest, model: &str) -> Result<(), CodecError>;
    fn meter(&self, request: &mut WireRequest, purpose: Purpose) -> Box<dyn Meter>;

    fn decode(&self, request: &WireRequest, purpose: Purpose) -> Result<Inbound, CodecError>;
    fn encode(&self, request: &ir::Request, purpose: Purpose) -> Result<Outbound, CodecError>;
    fn turn(&self, input: &[u8], output: &[u8]) -> Result<Vec<ir::Message>, CodecError>;
}

pub struct Inbound {
    pub request: ir::Request,
    pub losses: Vec<Loss>,
    pub reply: Box<dyn ReplyEncoder>,
}

pub struct Outbound {
    pub request: WireRequest,
    pub losses: Vec<Loss>,
    pub reply: Box<dyn ReplyDecoder>,
}

pub trait ReplyDecoder: Send + Sync {
    fn response(&self, body: &[u8]) -> Result<Converted<ir::Response>, CodecError>;
    fn stream(&self) -> Box<dyn StreamDecoder>;
    fn count(&self, body: &[u8]) -> Result<u64, CodecError>;
}

pub trait ReplyEncoder: Send + Sync {
    fn response(&self, response: &ir::Response) -> Result<Converted<Bytes>, CodecError>;
    fn stream(&self) -> Box<dyn StreamEncoder>;
    fn count(&self, tokens: u64) -> Bytes;
}

pub trait StreamDecoder: Send {
    fn push(&mut self, chunk: &[u8], events: &mut Vec<ir::Event>) -> Result<(), CodecError>;
    fn finish(&mut self, events: &mut Vec<ir::Event>) -> Result<(), CodecError>;
    fn losses(&mut self) -> Vec<Loss>;
}

pub trait StreamEncoder: Send {
    fn push(&mut self, event: ir::Event, out: &mut BytesMut) -> Result<(), CodecError>;
    fn finish(&mut self, out: &mut BytesMut) -> Result<Option<Bytes>, CodecError>;
    fn losses(&mut self) -> Vec<Loss>;
}

pub trait ModelsCodec: Send + Sync {
    fn request(&self) -> WireRequest;
    fn decode(&self, body: &[u8]) -> Result<Vec<ir::Model>, CodecError>;
    fn encode(&self, models: &[ir::Model]) -> Bytes;
}

pub trait ErrorCodec: Send + Sync {
    fn decode(&self, status: StatusCode, body: &[u8]) -> ir::Error;
    fn encode(&self, error: &ir::Error) -> WireResponse<Bytes>;
}

#[derive(Debug)]
pub struct Converted<T> {
    pub value: T,
    pub losses: Vec<Loss>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    pub path: String,
    pub kind: LossKind,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossKind {
    Unsupported,
    Approximated,
    Unimplemented,
    Supplied,
}

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("invalid {dialect:?} message: {message}")]
    Invalid { dialect: Dialect, message: String },
    #[error("{0:?} has to be expanded first")]
    NeedsHistory(ir::Previous),
    #[error("{path} cannot be sent to {target:?}: {reason}")]
    Unportable {
        path: String,
        target: Dialect,
        reason: &'static str,
    },
}
