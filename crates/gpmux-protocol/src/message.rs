//! HTTP messages without a destination: the host and the credentials are
//! added by the channel.

use bytes::Bytes;
use futures_core::Stream;
use http::{HeaderMap, Method, StatusCode};
use std::{fmt, pin::Pin};

pub type TransportError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Transport chunks; a chunk need not end where an event does.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, TransportError>> + Send + 'static>>;

pub enum Body {
    Bytes(Bytes),
    Stream(ByteStream),
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes(bytes) => write!(f, "Bytes({})", bytes.len()),
            Self::Stream(_) => f.write_str("Stream(..)"),
        }
    }
}

/// `path` and `query` keep their original percent encoding; `query` has no
/// leading `?`. Request bodies are buffered so an attempt can be repeated.
#[derive(Debug, Clone)]
pub struct WireRequest {
    pub method: Method,
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: Bytes,
}

#[derive(Debug)]
pub struct WireResponse<B = Body> {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: B,
}
