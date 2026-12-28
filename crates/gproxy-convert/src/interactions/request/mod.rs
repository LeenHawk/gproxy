//! `CreateInteraction` bodies. Unlike GenerateContent, the model and the streaming mode
//! are part of them.
mod decode;
mod encode;

pub(super) use decode::decode;
pub(super) use encode::encode;
