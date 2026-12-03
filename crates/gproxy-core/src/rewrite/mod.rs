//! Operator rewrite rules: compilation at assembly time, selection and
//! application at execution time. Regexes and paths compile once per
//! configuration revision; execution never re-validates rule rows. Visible
//! order is execution order and every rule sees the previous rule's output.

mod action;
mod apply;
mod cache;
mod content;
mod json_edit;
pub use action::RuleAction;
mod compile;
mod condition;
pub use condition::{BodyCondition, HeaderCondition};
pub(crate) use gproxy_convert::json_path;
mod select;
mod stream;

pub use apply::{apply_body, apply_headers, apply_query, apply_unit};
pub(crate) use compile::glob_to_regex;
pub use compile::{RewriteCompileError, compile_rule};
pub use select::{Phase, RewriteContext, SelectedRules, select_rules};
pub use stream::StreamRewriter;
pub(crate) use stream::event_type_for;

/// Whether an operator's pattern matches. One that gives up at run time (a
/// lookaround or backreference past the backtrack limit) counts as no match.
pub(crate) fn is_match(pattern: &fancy_regex::Regex, text: &str) -> bool {
    pattern.is_match(text).unwrap_or_else(|error| {
        tracing::warn!(pattern = pattern.as_str(), %error, "pattern gave up; treated as no match");
        false
    })
}

#[derive(Debug, thiserror::Error)]
pub enum RewriteError {
    #[error("invalid JSON for rule: {0}")]
    InvalidJson(String),
    /// A selected header value is not visible ASCII/UTF-8; it is never decoded lossily.
    #[error("header `{0}` has a value that cannot be processed as text")]
    NonTextHeader(String),
    #[error("rewritten header `{0}` is not a valid header value")]
    InvalidHeaderValue(String),
    #[error("body is not UTF-8 text")]
    NonUtf8Body,
    #[error("stream unit exceeds {0} bytes")]
    UnitTooLarge(u64),
    #[error("malformed JSON array stream")]
    MalformedJsonArray,
}

impl From<RewriteError> for crate::CoreError {
    fn from(error: RewriteError) -> Self {
        Self::Rewrite(error.to_string())
    }
}
