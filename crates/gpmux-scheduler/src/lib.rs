//! Scheduling uses a read-only projection. No request bodies, secrets or network clients enter it.
#![forbid(unsafe_code)]

mod expression;
pub mod policy;
mod runtime;
pub use expression::Fields;
pub use runtime::Runtime;

use policy::Policy;
use web_time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateId(pub u64);

pub struct Request<'a> {
    pub user: &'a str,
    pub organization: Option<&'a str>,
    pub user_groups: &'a [&'a str],
    pub model_groups: &'a [&'a str],
    pub model: Option<&'a str>,
    pub operation: &'a str,
    pub streaming: bool,
}

/// Group by provider before choosing a credential so extra credentials do not boost provider weight.
pub struct Provider<'a> {
    pub id: &'a str,
    pub pool: &'a str,
    pub groups: &'a [&'a str],
    pub metrics: Metrics,
    pub candidates: &'a [Candidate<'a>],
}

/// An ID identifies one eligible target and conversion path in this snapshot.
/// Keep the paths of one credential adjacent, preferred path first.
pub struct Candidate<'a> {
    pub id: CandidateId,
    pub credential_id: &'a str,
    pub upstream_groups: &'a [&'a str],
    pub path: &'a str,
    pub lossless: Option<bool>,
    pub session_affinity: bool,
    pub metrics: Metrics,
}

/// A missing measurement is distinct from a measured zero.
#[derive(Debug, Clone, Copy, Default)]
pub struct Metrics {
    pub healthy: bool,
    pub weight: Option<u64>,
    pub active_requests: Option<u64>,
    pub available_slots: Option<u64>,
    pub first_token_millis: Option<u64>,
    pub remaining_quota: Option<u64>,
    pub quota_reset_millis: Option<u64>,
    pub estimated_calls: Option<u64>,
}

pub struct DecisionView<'a> {
    pub request: Request<'a>,
    pub providers: &'a [Provider<'a>],
    pub trigger: Trigger<'a>,
    pub attempts_left: u32,
    pub deadline: Instant,
}

pub enum Trigger<'a> {
    Initial,
    CapacityChanged,
    /// The engine has verified replay safety and excluded conversion failures.
    Retry {
        provider: &'a str,
        credential_id: &'a str,
        status: Option<u16>,
    },
}

pub struct Decision {
    pub rule: Option<String>,
    pub action: Action,
    pub reason: String,
}

pub enum Action {
    Select(CandidateId),
    WaitUntil(Instant),
    Stop,
}

/// Internal policy evaluator. The engine revalidates each selection and acquires permits.
pub trait Scheduler {
    fn decide(&self, policy: &Policy, view: &DecisionView<'_>) -> Result<Decision, PolicyError>;
}

#[derive(Debug)]
pub struct PolicyError {
    pub field: String,
    pub reason: String,
}
