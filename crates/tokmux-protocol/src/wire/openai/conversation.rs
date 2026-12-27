//! Conversation creation; source: Create Conversation.md. Response metadata is
//! documented as arbitrary JSON, unlike the request metadata string map.
use super::responses::input::InputItem;
use crate::Rest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateConversationRequestBody {
    #[serde(
        default,
        deserialize_with = "super::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub items: Option<Option<Vec<InputItem>>> = None,
    #[serde(
        default,
        deserialize_with = "super::responses::input::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub metadata: Option<Option<BTreeMap<String, String>>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
pub type CreateConversationRequest = crate::WireRequest<CreateConversationRequestBody>;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConversationResponseBody {
    pub id: String,
    pub created_at: i64,
    pub metadata: serde_json::Value,
    pub object: ConversationObject,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
pub type CreateConversationResponse = crate::WireResponse<ConversationResponseBody>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ConversationObject {
    #[serde(rename = "conversation")]
    Conversation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UpdateConversationRequestBody {
pub metadata: Option<BTreeMap<String,String>>,
    #[serde(default,flatten,skip_serializing_if="crate::Rest::is_empty")]
    pub rest:Rest=Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateItemsRequestBody {
pub items: Vec<InputItem>,
    #[serde(default,flatten,skip_serializing_if="crate::Rest::is_empty")]
    pub rest:Rest=Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Items {
pub object:String, pub data:Vec<crate::JsonObject>, pub first_id:Option<String>, pub last_id:Option<String>, pub has_more:bool,
    #[serde(default,flatten,skip_serializing_if="crate::Rest::is_empty")]
    pub rest:Rest=Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Deleted {
pub object:String,pub id:String,pub deleted:bool,
    #[serde(default,flatten,skip_serializing_if="crate::Rest::is_empty")]
    pub rest:Rest=Rest::new(),
}
