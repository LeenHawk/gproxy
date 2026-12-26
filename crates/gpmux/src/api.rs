//! Proxy operations available to an authenticated API caller.
use crate::{
    channel,
    convert::ConversionError,
    engine::Target,
    protocol::Operation,
    scheduler,
    transport::{Handshake, Request, Response, Socket},
};
use std::future::Future;

/// Scheduling reads metadata only, leaving one-shot uploads untouched.
#[derive(Clone)]
pub struct Route {
    pub operation: Operation,
    pub model: Option<String>,
    pub session: Option<String>,
    /// Intersect all native ownership constraints before scheduling a multi-file call.
    pub resources: Vec<Resource>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    /// A managed resource can be delivered in a different representation per target.
    Managed(crate::resource::ResourceId),
    File(String),
    Job(String),
    Voice(String),
    Response(String),
    Interaction(String),
    /// Created by CreateConversation, or named by a response that belongs to it.
    Conversation(String),
    /// An output item of a stored response, for `item_reference`.
    Item(String),
    RealtimeCall(String),
}

pub struct Call {
    pub route: Route,
    pub request: Request,
}

pub struct Connect {
    pub route: Route,
    pub handshake: Handshake,
}

pub trait Gateway {
    /// HTTP includes streamed media, job operations and WebRTC signaling.
    fn execute(&self, call: Call) -> impl Future<Output = Result<Reply, Error>> + Send;

    /// Open a duplex session for Responses WebSocket, Realtime or Live.
    /// For a known target the upstream accepts the handshake before the host upgrades.
    fn connect(&self, request: Connect) -> impl Future<Output = Result<Connection, Error>> + Send;
}

pub struct Reply {
    /// Only an exchange dispatched to a provider has an upstream target.
    pub target: Option<Target>,
    pub response: Response,
}

/// Reconnect is client-driven. Closing a control socket does not hang up a WebRTC call.
pub struct Connection {
    /// None until the first Responses or Gemini Live frame supplies a model.
    pub target: Option<Target>,
    pub subprotocol: Option<String>,
    pub socket: Socket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    Unavailable,
    Conflict,
    /// Never stored, evicted or owned by another caller.
    Missing,
    Expired,
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "state access failed",
            Self::Conflict => "state changed concurrently",
            Self::Missing => "previous response not found, it may not have completed",
            Self::Expired => "previous response has expired",
        })
    }
}

impl std::error::Error for StateError {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn invalid(field: &str, reason: &str) -> Error {
    Error::InvalidRequest {
        field: field.to_owned(),
        reason: reason.to_owned(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn invalid_response(field: &str, reason: &str) -> Error {
    Error::Upstream(channel::Failure::InvalidResponse(format!(
        "{field}: {reason}"
    )))
}

#[derive(Debug)]
pub enum Error {
    InvalidRequest {
        field: String,
        reason: String,
    },
    Rewrite(String),
    Unavailable,
    Capacity,
    CandidateQuota,
    #[cfg(not(target_arch = "wasm32"))]
    Accounting(crate::engine::accounting::Error),
    /// The key, token or session is unknown, expired, revoked or disabled.
    Unauthenticated,
    Forbidden,
    NoTarget,
    /// The request cannot be expressed for the selected target.
    Conversion(ConversionError),
    /// The upstream did its work, but its reply could not be converted.
    Reply(ConversionError),
    State(StateError),
    Resource(crate::resource::Error),
    Policy(scheduler::PolicyError),
    Limit,
    Upstream(channel::Failure),
    ClientTransport(String),
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest { .. } => "invalid request",
            Self::Rewrite(_) => "request rewrite failed",
            Self::Capacity => "upstream capacity unavailable",
            Self::CandidateQuota => "upstream budget exhausted",
            Self::Unavailable => "gateway service unavailable",
            #[cfg(not(target_arch = "wasm32"))]
            Self::Accounting(_) => "accounting failed",
            Self::Policy(_) => "invalid scheduling policy",
            Self::Resource(_) => "resource access failed",
            Self::State(error) => return error.fmt(f),
            Self::Limit => "execution limit reached",
            Self::Unauthenticated => "invalid credentials",
            Self::Forbidden => "access denied",
            Self::NoTarget => "no eligible target",
            Self::Conversion(_) => "protocol conversion failed",
            Self::Reply(_) => "upstream reply cannot be converted",
            Self::Upstream(_) => "upstream request failed",
            Self::ClientTransport(_) => "client transport failed",
            Self::Cancelled => "request cancelled",
        })
    }
}

impl std::error::Error for Error {}

impl From<ConversionError> for Error {
    fn from(error: ConversionError) -> Self {
        Self::Conversion(error)
    }
}
