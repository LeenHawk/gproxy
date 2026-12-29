//! Outbound HTTP and WebSocket transports.
//!
//! The caller supplies effective connection parameters and prepared requests.
//! Profiles, credentials, routing, deadlines and concurrency limits belong to it.
#![forbid(unsafe_code)]

mod cli;
mod client;
mod config;
mod error;
#[cfg(all(target_arch = "wasm32", feature = "fetch"))]
mod fetch;
mod outbound;
mod pool;

pub use cli::CliProfile;
pub use client::Client;
pub use config::{
    Alpn, ConnectionConfig, EmulationConfig, Fingerprint, Http2Setting, Http2Settings, ProxyConfig,
    PseudoHeader, RetryPolicy, StreamPriority, TlsVersion,
};
pub use error::Error;
#[cfg(all(target_arch = "wasm32", feature = "fetch"))]
pub use fetch::FetchClient;
#[cfg(all(target_arch = "wasm32", feature = "workers"))]
pub use fetch::workers::accept as accept_workers_websocket;
pub use outbound::{ClientFuture, Connection, OutboundClient};
#[cfg(target_arch = "wasm32")]
pub use pool::ClientFactory;
pub use pool::ClientPool;

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
pub use {wreq, wreq_util};
