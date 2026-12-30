//! Chooses one target from a read-only snapshot. No request bodies, secrets or network clients enter it.
#![forbid(unsafe_code)]

mod expression;
mod runtime;
pub use expression::Fields;
pub use gproxy_expression::Expression;
pub use runtime::Runtime;

use serde::{Deserialize, Serialize};
use std::num::{NonZeroU32, NonZeroU64};
use web_time::Instant;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Scheduling {
    pub prefer_session: bool,
    pub on_capacity: Capacity,
    pub on_failure: Fallback,
    pub providers: Selection,
    pub credentials: Selection,
    /// The first one that matches the request applies.
    pub rules: Vec<Rule>,
}

/// What it leaves out follows the settings for all requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(rename = "SchedulingRule", optional_fields)
)]
pub struct Rule {
    pub name: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<bool>"))]
    pub disabled: bool,
    /// Matches every request if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Expression>,
    #[serde(default)]
    pub providers: Selection,
    #[serde(default)]
    pub credentials: Selection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_capacity: Option<Capacity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_failure: Option<Fallback>,
    /// Never more than the limit for all requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<NonZeroU32>,
}

/// Order keys are compared in turn. Weights decide between what is still tied.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct Selection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<Expression>,
    #[cfg_attr(feature = "ts", ts(as = "Option<Vec<Order>>"))]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<Order>,
}

/// Missing measurements sort after known values in either direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Order {
    Asc(Expression),
    Desc(Expression),
}

/// The settings that apply to one request.
#[derive(Clone, Copy)]
pub struct Policy<'a> {
    pub prefer_session: bool,
    pub on_capacity: &'a Capacity,
    pub on_failure: Fallback,
    pub attempts: Option<NonZeroU32>,
    pub providers: Choice<'a>,
    pub credentials: Choice<'a>,
}

#[derive(Clone, Copy)]
pub struct Choice<'a> {
    pub filter: Option<&'a Expression>,
    pub order: &'a [Order],
}

impl Default for Scheduling {
    fn default() -> Self {
        Self {
            prefer_session: true,
            on_capacity: Capacity::Stop,
            on_failure: Fallback::NextCandidate,
            providers: Selection::default(),
            credentials: Selection::default(),
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Capacity {
    Stop,
    WaitMillis(NonZeroU64),
}

/// Applies only to upstream failures already cleared for replay by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Fallback {
    Stop,
    SameCredential,
    /// Another credential of the same provider for the same native model.
    NextCredential,
    NextProvider,
    /// Another credential for the same native model, then any other model or provider.
    NextCandidate,
}

/// How one provider picks among its credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CredentialStrategy {
    /// Take turns, within a session too.
    RoundRobin,
    /// The one whose quota resets first. Ties take turns.
    EarliestReset,
    /// A stable hash of the session. Without a session, take turns.
    Sticky,
    /// Stay on the credential of the session. A new session takes the next turn.
    RoundRobinAffinity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateId(pub u64);

/// One native model of a provider. Group by it before choosing a credential so extra credentials
/// do not boost its weight.
pub struct Provider<'a> {
    pub id: &'a str,
    pub model: Option<&'a str>,
    /// Higher tiers are backups. They serve only while no lower one has an eligible candidate.
    pub tier: u32,
    pub groups: &'a [&'a str],
    pub metrics: Metrics,
    /// None takes turns by the weight of the credentials.
    pub credential_strategy: Option<CredentialStrategy>,
    pub candidates: &'a [Candidate<'a>],
}

/// An ID identifies one eligible target in this snapshot. A credential has at
/// most one per native model, and whether it needs a protocol conversion is not
/// visible here.
pub struct Candidate<'a> {
    pub id: CandidateId,
    pub credential_id: &'a str,
    pub upstream_groups: &'a [&'a str],
    pub session_affinity: bool,
    pub metrics: Metrics,
}

/// A missing measurement is distinct from a measured zero.
#[derive(Debug, Clone, Copy, Default)]
pub struct Metrics {
    pub weight: Option<u64>,
    pub active_requests: Option<u64>,
    /// None means no known limit.
    pub available_slots: Option<u64>,
    pub first_token_millis: Option<u64>,
    pub remaining_quota: Option<u64>,
    pub quota_reset_millis: Option<u64>,
}

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub user: &'a str,
    pub organization: Option<&'a str>,
    pub user_groups: &'a [&'a str],
    pub model_groups: &'a [&'a str],
    /// The public model. Each one has its own turns.
    pub model: Option<&'a str>,
    pub operation: &'a str,
    pub streaming: bool,
}

pub struct View<'a> {
    pub request: Request<'a>,
    /// Identifies the session across instances.
    pub session: Option<&'a str>,
    pub providers: &'a [Provider<'a>],
    /// The engine has verified replay safety and excluded conversion failures.
    pub failed: Option<Failed<'a>>,
    pub deadline: Instant,
}

#[derive(Clone, Copy)]
pub struct Failed<'a> {
    pub provider: &'a str,
    pub model: Option<&'a str>,
    pub credential_id: &'a str,
}

/// The engine revalidates each selection and acquires permits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Select(CandidateId),
    WaitUntil(Instant),
    Stop,
}

#[derive(Debug)]
pub struct PolicyError {
    pub field: String,
    pub reason: String,
}
