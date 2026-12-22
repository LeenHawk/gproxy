//! Proxy operations available to an authenticated API caller.
use crate::{
    channel,
    convert::{self, ConversionError},
    engine::Target,
    protocol::Operation,
    scheduler,
    transport::{Handshake, Request, Response, Socket},
};
use std::future::Future;

/// Scheduling reads metadata only, leaving one-shot uploads untouched.
pub struct Route {
    pub operation: Operation,
    pub model: Option<String>,
    pub session: Option<String>,
    /// Existing resources constrain the target even when session affinity is optional.
    pub resource: Option<Resource>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    File(String),
    Job(String),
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
    /// A rejected handshake returns an error before the host upgrades the client.
    fn connect(&self, request: Connect) -> impl Future<Output = Result<Connection, Error>> + Send;
}

pub struct Reply {
    pub target: Target,
    pub response: Response,
}

/// Reconnect is client-driven. Closing a control socket does not hang up a WebRTC call.
pub struct Connection {
    pub target: Target,
    pub subprotocol: Option<String>,
    pub socket: Socket,
}

#[derive(Debug)]
pub enum Error {
    Forbidden,
    NoTarget,
    Conversion(ConversionError),
    State(convert::state::StateError),
    Policy(scheduler::PolicyError),
    Rewrite(crate::rewrite::Error),
    Limit,
    Upstream(channel::Failure),
    ClientTransport(String),
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Rewrite(_) => "message rewrite failed",
            Self::Policy(_) => "invalid scheduling policy",
            Self::State(_) => "state access failed",
            Self::Limit => "execution limit reached",
            Self::Forbidden => "access denied",
            Self::NoTarget => "no eligible target",
            Self::Conversion(_) => "protocol conversion failed",
            Self::Upstream(_) => "upstream request failed",
            Self::ClientTransport(_) => "client transport failed",
            Self::Cancelled => "request cancelled",
        })
    }
}

impl std::error::Error for Error {}

impl From<convert::Error> for Error {
    fn from(error: convert::Error) -> Self {
        match error {
            convert::Error::Conversion(detail) => Self::Conversion(detail),
            convert::Error::State(detail) => Self::State(detail),
            convert::Error::Upstream(detail) => Self::Upstream(detail),
            convert::Error::Limit => Self::Limit,
            convert::Error::Cancelled => Self::Cancelled,
        }
    }
}

impl From<crate::rewrite::Error> for Error {
    fn from(error: crate::rewrite::Error) -> Self {
        Self::Rewrite(error)
    }
}
