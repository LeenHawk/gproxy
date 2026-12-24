//! Refusals of a prompt that does not fit the model's context. Clients compact
//! their history on the exact words or code of their own protocol.
use serde_json::Value;

pub(crate) const CODE: &str = "context_length_exceeded";
const CLAUDE: &str = "prompt is too long";

/// Only the wordings the providers reserve for this refusal count. Any other
/// invalid request stays one.
pub(crate) fn exceeded(code: &str, message: &str) -> bool {
    match code {
        CODE => true,
        "invalid_request_error" => [
            CLAUDE,
            "input length and `max_tokens` exceed context limit",
            "This model's maximum context length is ",
        ]
        .iter()
        .any(|words| message.starts_with(words)),
        "INVALID_ARGUMENT" => {
            message.starts_with("The input token count")
                && message.contains("exceeds the maximum number of tokens allowed")
        }
        _ => false,
    }
}

/// The same test for the error object of an HTTP refusal.
pub(super) fn refused(error: &Value) -> bool {
    let message = error["message"].as_str().unwrap_or_default();
    ["code", "type", "status"]
        .iter()
        .filter_map(|name| error[name].as_str())
        .any(|code| exceeded(code, message))
}

pub(crate) fn claude(message: &str) -> String {
    match message.starts_with(CLAUDE) {
        true => message.to_owned(),
        false => format!("{CLAUDE}: {message}"),
    }
}
