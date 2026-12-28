//! OpenAI uses Unix seconds, Claude and Gemini use RFC 3339.
use super::Result;
use crate::family::error;
use chrono::{DateTime, Utc};
use web_time::UNIX_EPOCH;

pub(super) fn now() -> i64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_secs() as i64
}

pub(super) fn parse(text: &str) -> Result<i64> {
    DateTime::parse_from_rfc3339(text)
        .map(|time| time.timestamp())
        .map_err(|_| error("timestamp", "expected an RFC 3339 timestamp"))
}

pub(super) fn format(seconds: i64) -> Result<String> {
    let time: DateTime<Utc> =
        DateTime::from_timestamp(seconds, 0).ok_or_else(|| error("timestamp", "out of range"))?;
    // The Debug form is RFC 3339 with a Z suffix.
    Ok(format!("{time:?}"))
}
