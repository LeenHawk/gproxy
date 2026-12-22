//! The meaning of a generation, independent of dialect.
//!
//! Rules:
//! - Same-dialect traffic never comes through here.
//! - No unknown-field bag. A `Value` appears only where the vendors' own
//!   contract is "any JSON" (a JSON Schema). What the IR cannot hold is
//!   reported as a `Loss` by the codec that met it.
//! - `Option::None` means the client did not say. Codecs must not turn it into
//!   a default, except as `LossKind::Supplied`.
//! - Codecs destructure these types without `..`, so a new field fails to
//!   compile in every dialect until each has decided what to do with it.

mod content;
mod event;
mod request;
mod response;

pub use content::*;
pub use event::*;
pub use request::*;
pub use response::*;
