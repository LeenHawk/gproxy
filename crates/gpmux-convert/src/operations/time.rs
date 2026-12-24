//! Model dates can be calendar dates, RFC 3339 timestamps or Unix seconds.
use chrono::DateTime;

pub(super) fn parse(value: &str) -> Option<i64> {
    let midnight;
    let value = if value.len() == 10 {
        midnight = format!("{value}T00:00:00Z");
        &midnight
    } else {
        value
    };
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp())
}

pub(super) fn timestamp(seconds: i64) -> String {
    let date = DateTime::from_timestamp(seconds, 0).unwrap_or_default();
    format!("{date:?}")
}

pub(super) fn date(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0)
        .unwrap_or_default()
        .date_naive()
        .to_string()
}
