//! The native resources that a Responses exchange names and creates.
use super::binding::{resource_key, unavailable};
use crate::{Error, Resource, billing::Identity, cache::Cache, convert::ConversionError};
use futures_util::future::try_join_all;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::value::RawValue;
use std::time::Duration;

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type", default = "untyped")]
    kind: Option<String>,
    role: Option<IgnoredAny>,
    id: Option<String>,
}

/// Unlike null, a missing type can also mean a message.
fn untyped() -> Option<String> {
    Some(String::new())
}

impl Item {
    fn is_reference(&self) -> bool {
        match self.kind.as_deref() {
            None | Some("item_reference") => true,
            Some("") => self.role.is_none(),
            _ => false,
        }
    }
}

/// The conversation and the items that a request or client event refers to.
/// Previous responses are read together with the other metadata.
pub(crate) fn references(body: &[u8]) -> Result<Vec<Resource>, Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Conversation {
        Id(String),
        Object { id: String },
    }
    #[derive(Deserialize)]
    struct Fields<'a> {
        conversation: Option<Conversation>,
        /// Named `items` where a conversation is created.
        #[serde(borrow, alias = "items")]
        input: Option<&'a RawValue>,
    }
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let invalid = |field: &str| {
        Error::Conversion(ConversionError {
            field: field.into(),
            rule: None,
            reason: "references cannot be read".into(),
        })
    };
    let fields: Fields = serde_json::from_slice(body).map_err(|_| invalid("body"))?;
    let items: Vec<Item> = match fields.input {
        Some(input) if !input.get().starts_with('"') => {
            serde_json::from_str(input.get()).map_err(|_| invalid("input"))?
        }
        _ => Vec::new(),
    };
    let conversation = fields.conversation.map(|conversation| match conversation {
        Conversation::Id(id) | Conversation::Object { id } => Resource::Conversation(id),
    });
    let items = items.into_iter().filter(Item::is_reference);
    let items = items.filter_map(|item| item.id).map(Resource::Item);
    Ok(conversation.into_iter().chain(items).collect())
}

/// The IDs in a native Responses object that a later request can refer to.
#[derive(Deserialize)]
pub(crate) struct Issued {
    pub id: String,
    conversation: Option<Named>,
    store: Option<bool>,
    output: Option<Vec<Named>>,
}

#[derive(Deserialize)]
struct Named {
    id: Option<String>,
}

impl Issued {
    /// None for an event without a response.
    pub fn from_event(data: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Event {
            response: Issued,
        }
        let event: Event = serde_json::from_slice(data).ok()?;
        Some(event.response)
    }

    /// Whether the upstream keeps any items of this response.
    pub fn stored(&self) -> bool {
        self.store != Some(false) || self.conversation.is_some()
    }

    /// Bind the conversation and the finished items. Some upstreams number the
    /// items of each response, so the latest one with an ID counts.
    pub async fn hold(
        self,
        cache: &dyn Cache,
        identity: &Identity,
        credential_id: &str,
        ttl: Duration,
    ) -> Result<(), Error> {
        if !self.stored() {
            return Ok(());
        }
        let owner = identity.namespace();
        let conversation = self.conversation.and_then(|named| named.id);
        let items = self.output.into_iter().flatten();
        let items = items.filter_map(|named| named.id).map(Resource::Item);
        let keys: Vec<_> = conversation
            .map(Resource::Conversation)
            .into_iter()
            .chain(items)
            .filter_map(|resource| resource_key(&owner, &resource))
            .collect();
        let puts = keys
            .iter()
            .map(|key| cache.put(key, credential_id.into(), ttl));
        try_join_all(puts).await.map_err(unavailable)?;
        Ok(())
    }
}
