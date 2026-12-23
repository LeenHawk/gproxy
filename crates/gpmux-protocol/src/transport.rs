//! HTTP bodies and upgraded connections have different ownership and replay rules.
use bytes::Bytes;
use bytestring::ByteString;
use futures_core::Stream;
use futures_sink::Sink;
use http::{HeaderMap, Method, StatusCode};
use std::pin::Pin;

#[derive(Debug)]
pub struct Request<B = Body> {
    pub method: Method,
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: B,
}

#[derive(Debug)]
pub struct Response<B = Body> {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: B,
}

pub type Incoming<T> = Pin<Box<dyn Stream<Item = Result<T, StreamError>> + Send>>;

/// The content type and multipart boundary stay in the HTTP headers.
/// A stream can be consumed once. Replaying buffered bytes still requires a safe operation.
pub enum Body {
    Complete(Bytes),
    Stream(Incoming<Bytes>),
}

/// A decoded form part. A file can stream without buffering the entire upload.
#[derive(Debug)]
pub struct Part {
    pub headers: HeaderMap,
    pub body: Body,
}

pub type Multipart = Incoming<Part>;

/// A WebSocket handshake carries HTTP metadata but no media payload.
pub type Handshake = Request<()>;

/// The two halves progress independently. The sink applies backpressure.
pub struct Socket {
    pub incoming: Incoming<Frame>,
    pub outgoing: Pin<Box<dyn Sink<Frame, Error = StreamError> + Send>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Text(ByteString),
    Binary(Bytes),
}

/// Each transport handles ping and pong locally.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Data(Message),
    Close(Option<Close>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Close {
    pub code: u16,
    pub reason: String,
}

/// Preserve the cause of a failure after a response or socket has been handed off.
#[derive(Debug)]
pub enum StreamError {
    Client(String),
    Upstream(String),
    Processing(Box<dyn std::error::Error + Send + Sync>),
    Cancelled,
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Client(_) => "client transport failed",
            Self::Upstream(_) => "upstream transport failed",
            Self::Processing(_) => "stream processing failed",
            Self::Cancelled => "stream cancelled",
        })
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Processing(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

pub type ByteStream = Incoming<Bytes>;

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Complete(bytes) => f
                .debug_struct("Complete")
                .field("len", &bytes.len())
                .finish(),
            Self::Stream(_) => f.write_str("Stream(..)"),
        }
    }
}

/// A multipart part is binary data on the wire, independent of its MIME headers.
#[cfg(feature = "schema")]
impl schemars::JsonSchema for Part {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "BinaryPart".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "format": "binary" })
    }
}
