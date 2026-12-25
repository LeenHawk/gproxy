//! Presets and user-edited policies share one closed configuration language.
pub use gpmux_expression::Expression;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// Evaluate rules in order, then use the explicit default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SchedulingPolicy"))]
pub struct Policy {
    pub rules: Vec<Rule>,
    pub default: Strategy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SchedulingRule"))]
pub struct Rule {
    pub name: String,
    pub when: Expression,
    pub strategy: Strategy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Strategy {
    pub pools: Vec<String>,
    pub prefer_session: bool,
    pub providers: Selection,
    pub credentials: Selection,
    pub on_capacity: Capacity,
    pub on_failure: Fallback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Selection {
    pub filter: Option<Expression>,
    #[serde(default)]
    pub order: Vec<Order>,
    pub select: Select,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Select {
    First,
    RoundRobin,
    Random,
    WeightedRandom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Capacity {
    Stop,
    WaitMillis(NonZeroU64),
}

/// How one provider picks among its credentials that are tied after the filter
/// and order of the policy. It takes the place of the policy's `select`.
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

/// Applies only to upstream failures already cleared for replay by the engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

/// Missing measurements sort after known values in either direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Order {
    Asc(Expression),
    Desc(Expression),
}
