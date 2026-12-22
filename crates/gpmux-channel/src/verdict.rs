use bytes::Bytes;
use gpmux_protocol::WireResponse;
use http::header::RETRY_AFTER;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Return,
    Retry,
    Renew,
    CoolDown {
        scope: Scope,
        after: Option<Duration>,
    },
    Disable {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Account,
    Model,
}

pub fn standard_verdict(response: &WireResponse<Bytes>) -> Verdict {
    match response.status.as_u16() {
        401 => Verdict::Renew,
        429 => Verdict::CoolDown {
            scope: Scope::Account,
            after: response
                .headers
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok()?.trim().parse().ok())
                .map(Duration::from_secs),
        },
        408 | 500..=599 => Verdict::Retry,
        _ => Verdict::Return,
    }
}
