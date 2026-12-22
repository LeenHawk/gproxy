//! Operation-specific IR, field mappings and wire codecs.
//! Preserve unresolved references and source-specific fields until target selection.
#![forbid(unsafe_code)]

extern crate self as gpmux_protocol;

pub mod generation;
pub mod media;
pub mod transport;
pub mod wire;

pub use transport::{Request as WireRequest, Response as WireResponse};
pub use wire::{claude, gemini, openai};

/// Undeclared fields retained by native codecs for same-dialect round trips.
pub type Rest = serde_json::Map<String, serde_json::Value>;

use crate::transport::{Message, Request, Response};
use std::future::Future;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub dialect: String,
    pub name: String,
    pub transport: Transport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Http,
    WebSocket,
}

/// Each operation defines its own request, response, and incremental event types.
pub trait Ir {
    type Request;
    type Response;
    type Event;
}

/// Each call owns the context needed to restore names and references on the return path.
pub trait Protocol<I: Ir> {
    type Client: ClientReply<I>;
    type Upstream: UpstreamReply<I>;

    fn mappings(&self) -> &'static [Mapping];
    fn decode(
        &self,
        request: Request,
    ) -> impl Future<Output = Converted<(I::Request, Self::Client)>> + Send;
    fn encode(&self, request: I::Request) -> Converted<(Request, Self::Upstream)>;
}

pub trait UpstreamReply<I: Ir> {
    fn decode(self, response: Response) -> impl Future<Output = Converted<Output<I>>> + Send;
}

pub trait ClientReply<I: Ir> {
    fn encode(self, output: Output<I>) -> impl Future<Output = Converted<Response>> + Send;
}

pub enum Output<I: Ir> {
    Complete(I::Response),
    Stream(EventStream<I::Event>),
}

pub type EventStream<E> = std::pin::Pin<Box<dyn futures_core::Stream<Item = Converted<E>> + Send>>;

/// A session has two independent event sequences. Each protocol owns its turn state.
/// Implementations may buffer fragments or emit multiple events from one message.
pub trait SessionIr {
    type ClientEvent;
    type ServerEvent;
}

/// One codec instance per connected peer. Control frames stay in the transport.
pub trait SessionCodec<I: SessionIr> {
    fn mappings(&self) -> &'static [Mapping];
    fn decode_client(&mut self, message: Message) -> Converted<Vec<I::ClientEvent>>;
    fn encode_client(&mut self, event: I::ClientEvent) -> Converted<Vec<Message>>;
    fn decode_server(&mut self, message: Message) -> Converted<Vec<I::ServerEvent>>;
    fn encode_server(&mut self, event: I::ServerEvent) -> Converted<Vec<Message>>;
}

/// Static mapping tables and runtime reports share these rules for merges, splits, and defaults.
#[derive(Debug)]
pub struct Mapping {
    pub from: &'static [&'static str],
    pub to: &'static [&'static str],
    pub condition: &'static str,
    pub action: Action,
}

#[derive(Debug)]
pub enum Action {
    UnknownCapability(&'static str),
    Direct,
    Custom(&'static str),
    Default(&'static str),
    Lossy(&'static str),
    Ignored(&'static str),
    Unsupported(&'static str),
    Unimplemented(&'static str),
}

pub type Converted<T> = Result<Conversion<T>, ConversionError>;

#[must_use = "retain the applied mappings in the conversion report"]
pub struct Conversion<T> {
    pub value: T,
    pub applied: Vec<&'static Mapping>,
}

#[derive(Debug)]
pub struct ConversionError {
    pub field: String,
    pub rule: Option<&'static Mapping>,
    pub reason: String,
}
