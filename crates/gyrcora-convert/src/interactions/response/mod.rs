//! Complete `Interaction` resources.
mod decode;
mod encode;
mod usage;

pub(super) use decode::{decode, failure};
pub(crate) use encode::envelope;
pub(super) use encode::{encode, items};
