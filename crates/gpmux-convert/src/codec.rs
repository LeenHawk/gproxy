//! Mappings operate on typed native values. Framing and transport stay outside the IR.
use crate::{Converted, Mapping};
use gpmux_ir::{Ir, SessionIr};
use gpmux_protocol::{DuplexOperation, HttpOperation, StreamingOperation};

pub enum Output<I: Ir> {
    Complete(I::Response),
    Stream(EventStream<I::Event>),
}

pub type EventStream<E> = std::pin::Pin<Box<dyn futures_core::Stream<Item = Converted<E>> + Send>>;

/// Bind a native HTTP operation to a semantic family. Each request owns its reply state.
pub trait HttpMapping<N: HttpOperation, I: Ir> {
    type ClientState;
    type UpstreamState;

    fn mappings(&self) -> &'static [Mapping];
    fn decode_request(&self, request: N::Request) -> Converted<(I::Request, Self::ClientState)>;
    fn encode_request(&self, input: I::Request) -> Converted<(N::Request, Self::UpstreamState)>;
    fn decode_response(
        &self,
        state: Self::UpstreamState,
        response: N::Response,
    ) -> Converted<I::Response>;
    fn encode_response(
        &self,
        state: Self::ClientState,
        output: I::Response,
    ) -> Converted<N::Response>;
}

/// A native event can produce zero or more deltas. Finish validates EOF and drains buffered state.
pub trait StreamMapping<N: StreamingOperation, I: Ir>: HttpMapping<N, I> {
    fn decode_event(
        &self,
        state: &mut Self::UpstreamState,
        event: N::Event,
    ) -> Converted<Vec<I::Event>>;
    fn encode_event(
        &self,
        state: &mut Self::ClientState,
        event: I::Event,
    ) -> Converted<Vec<N::Event>>;
    fn finish_decode(&self, state: Self::UpstreamState) -> Converted<Vec<I::Event>>;
    fn finish_encode(&self, state: Self::ClientState) -> Converted<Vec<N::Event>>;
}

/// Each connected peer owns a mapper. Client and server events can arrive independently.
pub trait SessionMapping<N: DuplexOperation, I: SessionIr> {
    fn mappings(&self) -> &'static [Mapping];
    fn decode_client(&mut self, event: N::ClientEvent) -> Converted<Vec<I::ClientEvent>>;
    fn encode_client(&mut self, event: I::ClientEvent) -> Converted<Vec<N::ClientEvent>>;
    fn decode_server(&mut self, event: N::ServerEvent) -> Converted<Vec<I::ServerEvent>>;
    fn encode_server(&mut self, event: I::ServerEvent) -> Converted<Vec<N::ServerEvent>>;
}
