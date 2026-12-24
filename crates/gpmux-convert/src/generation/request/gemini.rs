//! Gemini GenerateContent requests. The model and streaming mode are part of the URL,
//! so the caller reads and writes them.
mod decode;
mod encode;
pub(crate) mod model;

pub(super) fn accepts_count(name: &str) -> bool {
    model::Model::new(Some(name)).candidates
}
mod parts;
mod tools;

pub(super) use decode::decode;
pub(super) use encode::encode;
