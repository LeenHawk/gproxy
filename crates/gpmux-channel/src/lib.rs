//! What one upstream expects, and nothing about why it was chosen.
//!
//! A channel sees one account and one request. It never learns about users,
//! routes, other accounts or the database, and it never retries: it says what
//! a failure means ([`Verdict`]) and the engine acts on it.

#![forbid(unsafe_code)]

mod auth;
mod channel;
pub mod channels;
mod client;
mod verdict;

pub use auth::{Auth, AuthError, Login, LoginStart, LoginStep, Renewed};
pub use channel::{Account, CallContext, Channel, ChannelError, ConfigKey, Descriptor};
pub use client::{BoxFuture, HttpClient};
pub use verdict::{Scope, Verdict, standard_verdict};
