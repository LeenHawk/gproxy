//! Operation semantics shared by native dialects. No transport or provider dependencies.
#![forbid(unsafe_code)]

pub mod generation;
pub mod media;

/// Identifies the originating wire format, including the operation and transport.
/// The issuer distinguishes incompatible sources that use the same wire format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub format: String,
    pub issuer: Option<String>,
}

/// Each operation defines its own request, response, and incremental event types.
pub trait Ir {
    type Request;
    type Response;
    type Event;
}

/// A session has two independent event sequences. Each protocol owns its turn state.
/// Implementations may buffer fragments or emit multiple events from one message.
pub trait SessionIr {
    type ClientEvent;
    type ServerEvent;
}
