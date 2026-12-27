//! Channels adapt provider-specific messages. The engine owns network calls, retries, and settlement.
#![forbid(unsafe_code)]
#[cfg(not(target_arch = "wasm32"))]
pub mod builtin;
mod refusal;
pub use refusal::{Reason, Refusal};

use gyrcora_protocol::{
    Operation,
    transport::{Body, Handshake, Request, Response, Socket},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub provider: String,
    pub credential_id: String,
    pub model: Option<String>,
    pub operation: Operation,
}

pub trait Channel {
    /// List native operations only. The protocol layer defines conversions.
    fn operations(&self, model: Option<&str>) -> &[Operation];

    /// Build the outbound request and return the reply context for this specific exchange.
    type Reply: ChannelReply;
    fn prepare(
        &self,
        target: &Target,
        request: Request,
    ) -> Result<(Outbound, Self::Reply), Failure>;
}

pub struct Outbound<B = Body> {
    pub endpoint: String,
    pub request: Request<B>,
}

pub trait ChannelReply {
    fn normalize(self, response: Response) -> Result<Response, Failure>;
}

/// Only channels with native duplex operations implement this interface.
pub trait SocketChannel: Channel {
    type Upgrade: ChannelUpgrade;
    fn prepare_connection(
        &self,
        target: &Target,
        handshake: Handshake,
    ) -> Result<(Outbound<()>, Self::Upgrade), Failure>;
}

pub trait ChannelUpgrade {
    fn normalize(self, headers: http::HeaderMap, socket: Socket) -> Result<Socket, Failure>;
}

#[derive(Debug)]
pub enum Failure {
    /// The credential could not be used. Nothing was sent for the request.
    Unavailable(String),
    Transport(String),
    Rejected(http::StatusCode),
    /// A refusal the channel understood, with the vendor's answer.
    Refused(Refusal, Box<Response<Vec<u8>>>),
    InvalidResponse(String),
}
