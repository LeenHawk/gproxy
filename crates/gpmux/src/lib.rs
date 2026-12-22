//! The [api] and [management] interfaces use independent caller sessions.
//! [engine] selects targets, [protocol] translates semantics, and [channel] handles provider-specific behavior.
#![forbid(unsafe_code)]

pub mod api;
pub use gpmux_channel as channel;
pub use gpmux_convert as convert;
pub use gpmux_scheduler as scheduler;
pub mod engine;
pub mod management;
pub use gpmux_protocol::{self as protocol, media, transport, wire};

pub use api::{Call, Connect, Connection, Error, Gateway, Reply, Resource, Route};
