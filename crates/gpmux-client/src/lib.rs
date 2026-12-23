//! Outbound HTTP and WebSocket transports.
//!
//! The caller supplies effective connection parameters and prepared requests.
//! Profiles, credentials, routing, deadlines and concurrency limits belong to it.
#![forbid(unsafe_code)]

mod client;
mod config;
mod error;
#[cfg(all(target_arch = "wasm32", feature = "fetch"))]
mod fetch;
mod outbound;
mod pool;

pub use client::Client;
pub use config::{
    Alpn, Backend, ConnectionConfig, EmulationConfig, Fingerprint, Http2Setting, Http2Settings,
    ProxyConfig, PseudoHeader, RetryPolicy, StreamPriority, TlsVersion,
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

#[cfg(all(feature = "reqwest-native", not(target_arch = "wasm32")))]
pub use reqwest_native;
#[cfg(all(feature = "reqwest", not(target_arch = "wasm32")))]
pub use {reqwest, reqwest_websocket};
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
pub use {wreq, wreq_util};

/// Preset names accepted by the compiled wreq backend; empty without it.
pub fn emulation_profiles() -> Vec<String> {
    #[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
    {
        wreq_util::Profile::VARIANTS
            .iter()
            .rev()
            .map(|profile| {
                serde_json::to_value(profile)
                    .expect("profile serialization")
                    .as_str()
                    .expect("profile name")
                    .to_owned()
            })
            .collect()
    }
    #[cfg(not(all(feature = "wreq", not(target_arch = "wasm32"))))]
    {
        Vec::new()
    }
}
