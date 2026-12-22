use crate::Rest;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Interaction, InteractionError, InteractionStep, InteractionUsage};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event_type")]
pub enum InteractionStreamEvent {
    #[serde(rename = "interaction.created")]
    Created(InteractionEvent),
    #[serde(rename = "interaction.completed")]
    Completed(InteractionEvent),
    #[serde(rename = "interaction.status_update")]
    StatusUpdate(InteractionStatusEvent),
    #[serde(rename = "step.start")]
    StepStart(InteractionStepEvent),
    #[serde(rename = "step.delta")]
    StepDelta(InteractionStepEvent),
    #[serde(rename = "step.stop")]
    StepStop(InteractionStepEvent),
    #[serde(rename = "error")]
    Error(InteractionErrorEvent),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionEvent {
    pub interaction: Interaction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionStatusEvent {
    pub interaction_id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<InteractionUsage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionStepEvent {
    pub index: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<InteractionStep> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<InteractionDelta> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_usage: Option<InteractionUsage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_usage: Option<InteractionUsage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionDelta {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Value> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_usage: Option<InteractionUsage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InteractionErrorEvent {
    pub error: InteractionError,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
