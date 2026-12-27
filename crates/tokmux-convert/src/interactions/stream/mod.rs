//! Interaction events. Steps are numbered and may overlap, each with its own deltas.
mod decode;
mod encode;

pub(super) use decode::Decoder;
pub(super) use encode::Encoder;
