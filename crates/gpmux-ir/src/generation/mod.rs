//! Generation IR shared by Chat, Responses, Messages and GenerateContent.
//! Keep source order, field presence and exact controls until target selection.
//! Protocol-specific wire types remain responsible for syntax and validation.
mod content;
mod event;
mod request;
mod response;
mod tools;

pub use content::*;
pub use event::*;
pub use request::*;
pub use response::*;
pub use tools::*;

use crate::Ir;
use bytes::Bytes;

pub struct Generation;

impl Ir for Generation {
    type Request = Input;
    type Response = Output;
    type Event = Event;
}

/// Preserve explicit null where a protocol distinguishes it from omission.
#[derive(Debug, Default, Clone, PartialEq)]
pub enum Field<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

/// Exact JSON bytes for open-ended values such as schemas and tool arguments.
pub struct Json(pub Bytes);
