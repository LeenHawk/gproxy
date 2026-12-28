//! OpenAI Chat Completions requests.
mod decode;
mod encode;

pub(super) use decode::decode;
pub(super) use encode::{cache_options, encode};
