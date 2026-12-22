//! One call from an API key to a settled answer.
//!
//! ```text
//! admit    key            -> Caller       pure, from the snapshot
//! plan     Caller + model -> Plan         pure, from the snapshot
//! adapt    dialects       -> Route        pure
//! execute  Plan           -> Reply        the only stage that does I/O
//! settle   Reply ends     -> UsageRecord  exactly once
//! ```
//!
//! The engine declares what it needs from storage ([`ports`]); the store crate
//! implements it. Nothing here names a database, an HTTP server or a channel.

#![forbid(unsafe_code)]

mod adapt;
mod engine;
pub mod ports;
mod settle;
mod snapshot;

pub use adapt::{Route, choose};
pub use engine::{Call, Engine, EngineError, Plan, Reply, Target};
pub use settle::{Outcome, Settlement};
pub use snapshot::{Caller, Credential, Provider, RouteEntry, Snapshot};
