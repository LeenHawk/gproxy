//! IR to native responses, one encoder per client protocol. Items arrive flattened: a
//! message holds only text, refusals, media and code.
pub(super) mod chat;
pub(in crate::generation) mod claude;
pub(super) mod gemini;
pub(super) mod responses;

use super::{Options, Report, Result, cite, error, id, items, media, replay, usage};
use gyrcora_ir::generation::{Attachment, Candidate, Logprob, Output, Token};
use serde_json::{Value, json};

/// The answer of a protocol without candidates.
fn single(output: &mut Output) -> Result<Option<Candidate>> {
    if output.candidates.len() > 1 {
        return Err(error("candidates", "the client has a single answer"));
    }
    Ok(output.candidates.pop())
}

/// OpenAI's form of token probabilities.
fn logprob(native: &Logprob) -> Value {
    let token = |token: &Token| {
        json!({
            "token": token.text, "logprob": token.logprob,
            "bytes": token.bytes.as_deref().unwrap_or(token.text.as_bytes()),
        })
    };
    let mut value = token(&native.token);
    value["top_logprobs"] = native.alternatives.iter().map(token).collect();
    value
}

/// What remains of media the client cannot receive.
fn transcript(attachment: Attachment, report: &mut Report) -> Option<String> {
    let transcript = attachment.transcript.filter(|text| !text.is_empty());
    report.loss(
        "content.media",
        match transcript {
            Some(_) => "only the transcript of the audio is delivered",
            None => "the client cannot receive this generated media",
        },
    );
    transcript
}
