//! What a request says, and how to say it in another dialect.
//!
//! Everything here is a synchronous function of its input: no I/O, no async
//! trait, no host capability. A conversion that needs something it was not
//! given returns an error naming it, and the engine decides what to do.

#![forbid(unsafe_code)]

pub mod codec;
pub mod ir;
mod message;
mod operation;
mod usage;

pub use message::{Body, ByteStream, TransportError, WireRequest, WireResponse};
pub use operation::{Dialect, Operation, OperationKey};
pub use usage::{Usage, UsageReader};
