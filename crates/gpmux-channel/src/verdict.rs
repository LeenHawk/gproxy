use bytes::Bytes;
use gpmux_protocol::WireResponse;
use http::header::RETRY_AFTER;
use std::time::Duration;

/// What a failed response means for the account that got it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The request is at fault. Give the response to the client.
    Return,
    /// A passing upstream fault. The account is fine.
    Retry,
    /// The access token was refused. Renew once, then try again.
    Renew,
    /// Limited: use another account until `after` has passed.
    CoolDown {
        scope: Scope,
        after: Option<Duration>,
    },
    /// Unusable until an operator acts.
    Disable { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Account,
    /// Only the model that was asked for.
    Model,
}

/// By status alone, for upstreams that use statuses conventionally.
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
