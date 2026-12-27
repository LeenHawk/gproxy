//! A stored conversation and the forms its items take.
use super::{Metadata, invalid, not_found};
use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::{
    Value, json,
    value::{RawValue, to_raw_value},
};
use std::collections::{BTreeMap, HashSet};

pub(super) type Fields = BTreeMap<String, Box<RawValue>>;
pub(super) type Items = Vec<Box<RawValue>>;

#[derive(Serialize, Deserialize)]
pub(super) struct Conversation {
    created_at: i64,
    /// Changes with the items only, so new metadata does not disturb a turn.
    pub revision: u64,
    pub metadata: Metadata,
    pub items: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    /// Unique here. Some upstreams number the items of each response.
    pub id: String,
    /// As sent or received, but without encrypted reasoning.
    item: Box<RawValue>,
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    role: Option<String>,
}

impl Head {
    fn of(item: &RawValue) -> Result<Self, Error> {
        serde_json::from_str(item.get()).map_err(|_| invalid("input", "not a Responses item"))
    }

    fn kind(&self) -> &str {
        match &self.kind {
            Some(kind) => kind,
            None if self.role.is_some() => "message",
            None => "item_reference",
        }
    }
}

/// Refuse input that could not be sent again on a later turn.
pub(super) fn check(item: &RawValue) -> Result<(), Error> {
    match Head::of(item)?.kind() {
        "item_reference" => Err(invalid(
            "input",
            "a gateway conversation already includes its items and cannot resolve references",
        )),
        "reasoning" => Ok(()),
        _ if sealed(&value(item)?) => Err(invalid(
            "input",
            "a gateway conversation cannot keep encrypted items",
        )),
        _ => Ok(()),
    }
}

fn sealed(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields
            .iter()
            .any(|(name, value)| name == "encrypted_content" && !value.is_null() || sealed(value)),
        Value::Array(values) => values.iter().any(sealed),
        _ => false,
    }
}

impl Conversation {
    pub fn new(created_at: i64, metadata: Metadata) -> Self {
        Self {
            created_at,
            revision: 0,
            metadata,
            items: Vec::new(),
        }
    }

    pub fn append<'a>(
        &mut self,
        items: impl IntoIterator<Item = &'a Box<RawValue>>,
    ) -> Result<(), Error> {
        let mut used: HashSet<_> = self.items.iter().map(|entry| entry.id.clone()).collect();
        for item in items {
            let head = Head::of(item)?;
            let kind = head.kind();
            let item = match kind {
                // It asks for one compaction, not for another on every turn.
                "compaction_trigger" => continue,
                "reasoning" => {
                    let mut fields = fields(item)?;
                    fields.remove("encrypted_content");
                    raw(&fields)?
                }
                _ => item.clone(),
            };
            let id = match head.id {
                Some(id) if !id.is_empty() && !used.contains(&id) => id,
                _ => format!("{}_{}", prefix(kind), super::super::new_id()),
            };
            used.insert(id.clone());
            self.items.push(Entry { id, item });
        }
        self.revision += 1;
        Ok(())
    }

    pub fn delete(&mut self, id: &str) -> Result<(), Error> {
        let found = self.items.iter().position(|entry| entry.id == id);
        self.items.remove(found.ok_or_else(not_found)?);
        self.revision += 1;
        Ok(())
    }

    pub fn bytes(&self) -> usize {
        let items = self.items.iter();
        items.map(|entry| entry.item.get().len()).sum()
    }

    pub fn public(&self, id: &str) -> Value {
        json!({
            "id": id,
            "object": "conversation",
            "created_at": self.created_at,
            "metadata": self.metadata,
        })
    }

    /// The items as input for any upstream.
    pub fn replay(&self) -> Result<Items, Error> {
        let mut items = Vec::with_capacity(self.items.len());
        for entry in &self.items {
            items.extend(entry.replay()?);
        }
        Ok(items)
    }
}

impl Entry {
    fn replay(&self) -> Result<Option<Box<RawValue>>, Error> {
        let head = Head::of(&self.item)?;
        let kind = head.kind();
        // A compaction only repeats items that are still here.
        if matches!(kind, "reasoning" | "compaction") {
            return Ok(None);
        }
        if sealed(&value(&self.item)?) {
            return Err(invalid(
                "conversation",
                "contains an encrypted item that only its issuer can read",
            ));
        }
        if head.id.is_none() {
            return Ok(Some(self.item.clone()));
        }
        let mut fields = fields(&self.item)?;
        // An upstream that knows the ID would ask for the omitted reasoning.
        if matches!(
            kind,
            "message"
                | "function_call"
                | "function_call_output"
                | "custom_tool_call"
                | "custom_tool_call_output"
                | "computer_call_output"
        ) {
            fields.remove("id");
        } else {
            fields.insert("id".into(), raw(&self.id)?);
        }
        raw(&fields).map(Some)
    }

    /// Callers may leave out what OpenAI always returns.
    pub fn public(&self) -> Result<Value, Error> {
        let kind = Head::of(&self.item)?;
        let mut item = value(&self.item)?;
        item["id"] = self.id.as_str().into();
        if kind.kind() == "message" {
            item["type"] = "message".into();
            if item["status"].is_null() {
                item["status"] = "completed".into();
            }
            if let Value::String(text) = &item["content"] {
                item["content"] = if item["role"] == "assistant" {
                    json!([{"type": "output_text", "text": text, "annotations": [], "logprobs": []}])
                } else {
                    json!([{"type": "input_text", "text": text}])
                };
            }
        }
        Ok(item)
    }
}

fn prefix(kind: &str) -> &str {
    match kind {
        "message" => "msg",
        "reasoning" => "rs",
        "function_call" => "fc",
        "function_call_output" => "fco",
        "custom_tool_call" => "ctc",
        "custom_tool_call_output" => "ctco",
        "web_search_call" => "ws",
        "file_search_call" => "fs",
        "computer_call" => "cu",
        "image_generation_call" => "ig",
        "code_interpreter_call" => "ci",
        "compaction" => "cmp",
        _ => "item",
    }
}

fn fields(item: &RawValue) -> Result<Fields, Error> {
    serde_json::from_str(item.get()).map_err(|_| Error::Unavailable)
}

fn value(item: &RawValue) -> Result<Value, Error> {
    serde_json::from_str(item.get()).map_err(|_| Error::Unavailable)
}

pub(super) fn raw(value: &impl Serialize) -> Result<Box<RawValue>, Error> {
    to_raw_value(value).map_err(|_| Error::Unavailable)
}
