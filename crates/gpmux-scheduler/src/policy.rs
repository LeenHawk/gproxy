//! Presets and user-edited policies share one closed configuration language.
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// Evaluate rules in order, then use the explicit default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub rules: Vec<Rule>,
    pub default: Strategy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    pub when: Condition,
    pub strategy: Strategy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strategy {
    pub pools: Vec<String>,
    pub prefer_session: bool,
    pub providers: Selection,
    pub credentials: Selection,
    pub on_capacity: Capacity,
    pub on_failure: Fallback,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub filter: Option<Condition>,
    pub order: Vec<Order>,
    pub choose: Choose,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Choose {
    First,
    RoundRobin,
    Random,
    WeightedRandom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Capacity {
    Stop,
    WaitMillis(NonZeroU64),
}

/// Applies only to upstream failures already cleared for replay by the engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Fallback {
    Stop,
    SameCredential,
    NextCredential,
    NextProvider,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Condition {
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
    Team(String),
    Model(String),
    Operation(String),
    Streaming,
    Healthy,
    Lossless,
    AtLeast(Metric, u64),
    AtMost(Metric, u64),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Metric {
    Weight,
    ActiveRequests,
    AvailableSlots,
    FirstTokenMillis,
    RemainingQuota,
    QuotaResetMillis,
    EstimatedCalls,
}

/// Missing measurements sort after known values in either direction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Order {
    Ascending(Score),
    Descending(Score),
}

/// The evaluator only accepts named metrics and bounded arithmetic expressions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Score {
    Metric(Metric),
    Constant(i64),
    Add(Box<Score>, Box<Score>),
    Multiply(Box<Score>, Box<Score>),
    Divide(Box<Score>, Box<Score>),
}
