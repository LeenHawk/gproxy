//! What a refused request says about the credential that sent it.
use http::{HeaderMap, StatusCode, header::RETRY_AFTER};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    RateLimited,
    /// An allowance is used up until it resets.
    QuotaExhausted,
    /// The account has to be paid for first.
    Credit,
    /// The credential is not accepted, whatever the request.
    Unauthorized,
    /// Access to something was denied. It can also be the caller's mistake, so
    /// a single denial does not condemn the credential.
    Denied,
    /// The account does not have the requested model.
    ModelUnserved,
    /// Every credential would get the same answer.
    Request,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub reason: Reason,
    pub retry_after: Option<Duration>,
    /// Other models of the account still work.
    pub model_only: bool,
    /// The refused version of a credential that can be renewed.
    pub renewable: Option<i64>,
}

impl Refusal {
    pub fn new(reason: Reason) -> Self {
        Self {
            reason,
            retry_after: None,
            model_only: false,
            renewable: None,
        }
    }

    /// The statuses that need no body to be understood.
    pub fn from_status(status: StatusCode, headers: &HeaderMap) -> Option<Self> {
        let (reason, wait) = match status {
            StatusCode::UNAUTHORIZED => (Reason::Unauthorized, None),
            // Some vendors also refuse a single expensive request this way.
            StatusCode::PAYMENT_REQUIRED => (Reason::Credit, Some(Duration::from_secs(300))),
            StatusCode::TOO_MANY_REQUESTS => (Reason::RateLimited, None),
            _ => return None,
        };
        let stated = headers
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok()?.trim().parse().ok())
            .map(Duration::from_secs);
        Some(Self {
            retry_after: stated.or(wait),
            ..Self::new(reason)
        })
    }

    /// The vendor did no work, and another credential may be accepted.
    pub fn movable(&self) -> bool {
        self.reason != Reason::Request
    }
}
