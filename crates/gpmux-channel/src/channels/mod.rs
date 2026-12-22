//! Two drafts that test the contract: the plainest channel there is, and one
//! with a rotating credential and an expected client identity.

mod claudecode;
mod openai;

pub use claudecode::ClaudeCode;
pub use openai::OpenAi;
