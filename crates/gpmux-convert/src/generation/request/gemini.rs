//! Gemini GenerateContent requests. The model and streaming mode are part of the URL,
//! so the caller reads and writes them.
mod decode;
mod encode;
mod model;
mod parts;
mod tools;

pub(super) use decode::decode;
pub(super) use encode::encode;
