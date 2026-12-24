//! The engine keeps the full target and its conversion behind a scheduling ID.
pub mod access;
#[cfg(not(target_arch = "wasm32"))]
pub mod accounting;
mod capture;
#[cfg(not(target_arch = "wasm32"))]
pub mod duplex;
#[cfg(not(target_arch = "wasm32"))]
pub mod events;
#[cfg(not(target_arch = "wasm32"))]
pub mod execution;
#[cfg(not(target_arch = "wasm32"))]
mod log_writer;
#[cfg(not(target_arch = "wasm32"))]
mod maintenance;
#[cfg(not(target_arch = "wasm32"))]
pub mod routing;
#[cfg(not(target_arch = "wasm32"))]
pub mod settlement;
#[cfg(not(target_arch = "wasm32"))]
pub use maintenance::Maintenance;
pub mod limits;
mod metering;
mod pool;
mod socket;
mod turns;
#[cfg(not(target_arch = "wasm32"))]
mod usage_writer;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod vendor;
#[cfg(not(target_arch = "wasm32"))]
pub use usage_writer::{UsageFailure, UsageWriter};
mod upstream;
pub use crate::channel::Target;
use crate::convert::Converter;
pub use capture::{Capture, Captured};
#[cfg(not(target_arch = "wasm32"))]
pub use log_writer::{LogWriter, WriterStats};
pub use metering::Metering;
pub use pool::{Upstream, UpstreamConfig, UpstreamPool};
pub use socket::meter_socket;
pub use upstream::{UpstreamReply, prepare, prepare_connection, prepare_with};

/// How the selected target serves the requested operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    Native,
    Convert(Converter),
}

impl Path {
    /// Responses over a different transport still uses native IDs and model names.
    fn preserves_protocol(self) -> bool {
        match self {
            Self::Native => true,
            Self::Convert(converter) => converter.same_protocol_socket(),
        }
    }
}
