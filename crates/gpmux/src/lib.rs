//! The [api] and [management] interfaces use independent caller sessions.
//! [engine] selects targets, [protocol] defines native operations, [convert] translates through [ir], and [channel] handles provider-specific behavior.
#![forbid(unsafe_code)]

pub mod api;
pub use gpmux_channel as channel;
pub use gpmux_convert as convert;
pub use gpmux_expression as expression;
pub use gpmux_rewrite as rewrite;
pub use gpmux_scheduler as scheduler;
pub mod engine;
pub mod management;
pub use gpmux_file as file;
pub use gpmux_tokenizer as tokenizer;
pub use gpmux_ir as ir;
pub use gpmux_protocol::{self as protocol, transport, wire};
pub use gpmux_resource as resource;

pub use api::{Call, Connect, Connection, Error, Gateway, Reply, Resource, Route};
