//! Presets and user-edited policies share one closed configuration language.
pub use gpmux_expression::Expression;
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
    pub when: Expression,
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
    pub filter: Option<Expression>,
    #[serde(default)]
    pub order: Vec<Order>,
    pub select: Select,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Select {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[serde(rename_all = "lowercase")]
pub enum Order {
    Asc(Expression),
    Desc(Expression),
}
