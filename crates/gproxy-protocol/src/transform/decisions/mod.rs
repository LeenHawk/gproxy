//! Typed OpenAI/Gemini Decisions conversions.
//!
//! Both APIs answer yes/no, choice and score questions over shared input, but
//! OpenAI keeps questions in an array and Gemini in a map keyed by a question
//! id. Each request conversion returns a plan beside the target request; the
//! response conversion uses it to give every answer back under the name, in
//! the order and with the option values the client sent.
//!
//! What one side cannot express is refused, never dropped: images in Gemini
//! question instructions, audio, video and documents for OpenAI, more than
//! ten score levels for OpenAI, and an OpenAI refusal for a Gemini client.

mod gemini_openai;
mod openai_gemini;

pub use gemini_openai::{
    GeminiDecisionPlan, PreparedGeminiDecision, gemini_to_openai, openai_response_to_gemini,
};
pub use openai_gemini::{
    OpenAiDecisionPlan, PreparedOpenAiDecision, gemini_response_to_openai, openai_to_gemini,
};

/// Join onto `buffer` on a new line.
fn push_line(buffer: &mut String, text: &str) {
    if !buffer.is_empty() && !buffer.ends_with('\n') {
        buffer.push('\n');
    }
    buffer.push_str(text);
}
