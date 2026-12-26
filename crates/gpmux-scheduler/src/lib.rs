//! Chooses one target from a read-only snapshot. No request bodies, secrets or network clients enter it.
#![forbid(unsafe_code)]

mod runtime;
pub use runtime::Runtime;

use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use web_time::Instant;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Scheduling {
    pub prefer_session: bool,
    pub on_capacity: Capacity,
    pub on_failure: Fallback,
}

impl Default for Scheduling {
    fn default() -> Self {
        Self {
            prefer_session: true,
            on_capacity: Capacity::Stop,
            on_failure: Fallback::NextCandidate,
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
    pub weight: Option<u64>,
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
    pub session_affinity: bool,
    pub weight: Option<u64>,
    /// None means no known limit.
    pub available_slots: Option<u64>,
    pub quota_reset_millis: Option<u64>,
}

pub struct View<'a> {
    /// Identifies the session across instances.
    pub session: Option<&'a str>,
    /// The public model. Each one has its own turns.
    pub model: Option<&'a str>,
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
