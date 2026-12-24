//! Complete `Interaction` resources.
mod decode;
mod encode;
mod usage;

pub(super) use decode::{decode, failure};
pub(super) use encode::{encode, envelope, items};
