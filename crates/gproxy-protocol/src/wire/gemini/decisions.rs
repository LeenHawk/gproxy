//! Gemini Decisions API (beta), `POST /v1beta/decisions`. Verified 2026-12-04
//! against aistudio.google.com/api-reference/decisions/create-decision and
//! the Decisions guide. Questions and answers are maps keyed by the caller's
//! question id; input uses the Interactions content blocks; usage is the
//! Interactions usage object with zero output tokens.
use super::interactions::{InteractionContent, InteractionText, InteractionUsage};
use crate::{Rest, WireRequest, WireResponse};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::WireBuilder)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateDecisionRequestBody {
    pub model: String,
    pub input: DecisionInput,
    /// 1–1,000 questions. Keys match `[A-Za-z0-9_-]+`, up to 64 characters;
    /// the model never sees them.
    pub questions: BTreeMap<String, DecisionQuestion>,
    #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
    pub rest: Rest,
}

/// Shared context for every question. Tool-call, tool-result and thought
/// blocks are refused upstream.
#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[allow(clippy::large_enum_variant)]
pub enum DecisionInput {
    Text(String),
    Content(InteractionContent),
    Contents(Vec<InteractionContent>),
}

/// A question's instructions. Text only; adjacent blocks are concatenated
/// with no separator.
#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DecisionInstructions {
    Text(String),
    Content(DecisionTextContent),
    Contents(Vec<DecisionTextContent>),
}

#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DecisionTextContent {
    Text(InteractionText),
}

#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DecisionQuestion {
    /// Yes or no. Criteria say what yes and no mean when the question alone
    /// is ambiguous.
    Noul {
        instructions: DecisionInstructions,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        criteria: Option<DecisionNoulCriteria>,
        #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
        rest: Rest,
    },
    /// One of 2–255 options: option id to a description of when it applies,
    /// empty when the id explains itself. Upstream sorts the ids in UTF-8
    /// byte order.
    Choice {
        instructions: DecisionInstructions,
        criteria: BTreeMap<String, String>,
        #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
        rest: Rest,
    },
    /// 2–255 non-empty level descriptions from lowest to highest, indexed
    /// from 0.
    Score {
        instructions: DecisionInstructions,
        criteria: Vec<String>,
        #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
        rest: Rest,
    },
}

#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::WireBuilder)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DecisionNoulCriteria {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub true_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub false_description: Option<String>,
    #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
    pub rest: Rest,
}

#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[derive(gproxy_protocol_macros::WireBuilder)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateDecisionResponseBody {
    /// One answer per question, under the question's key.
    pub answers: BTreeMap<String, DecisionAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<InteractionUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_feedback: Option<serde_json::Value>,
    #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
    pub rest: Rest,
}

/// Probabilities are calibrated; `confidence` is the top outcome's
/// probability, `max(noul, 1 - noul)` for a yes/no answer.
#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, gproxy_protocol_macros::DeclaredFields,
)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DecisionAnswer {
    Noul {
        /// Probability of yes: within 0.01–0.99 on `gemini-decision-1`, the
        /// full 0–1 range on `gemini-decision-2`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        noul: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
        rest: Rest,
    },
    Choice {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        probabilities: BTreeMap<String, f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
        rest: Rest,
    },
    Score {
        /// Probability-weighted average of the level indices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        score: Option<f64>,
        /// Level index to the level's description.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        legend: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        probabilities: BTreeMap<String, f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
        rest: Rest,
    },
}

pub type CreateDecisionRequest = WireRequest<CreateDecisionRequestBody>;
pub type CreateDecisionResponse = WireResponse<CreateDecisionResponseBody>;
