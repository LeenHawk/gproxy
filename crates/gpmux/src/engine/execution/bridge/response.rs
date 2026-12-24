//! What the client has seen of one response, over all of its HTTP calls. Their
//! input and output are in the draft of the history.
use super::{
    super::history::Slot,
    Create, Fields, Items,
    calls::{Call, Item},
    control::Steer,
    raw,
    segment::Segment,
};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::collections::BTreeMap;
use tokio::sync::OwnedSemaphorePermit;

pub(super) struct Response {
    pub model: Option<String>,
    /// As the client named it.
    pub previous: Option<String>,
    /// The first request. Later ones only differ in their input.
    pub body: Bytes,
    /// The last request.
    pub sent: Bytes,
    /// The upstream or the gateway adds each finished call to it.
    pub conversation: bool,
    /// Input that is still held counts towards the limit of the connection.
    pub permits: Vec<OwnedSemaphorePermit>,
    /// Tools whose calls do not end the response.
    pub asynchronous: Vec<String>,
    /// The steering that asked for this response, until it is created.
    pub origin: Option<Steer>,

    /// None while the response waits for the client.
    pub segment: Option<Segment>,
    pub slot: Slot,
    pub id: String,
    /// From response.created, to report a response that is cut off.
    pub snapshot: Value,
    pub sequence: i64,
    /// Events are renumbered and refer to the ID and items of the whole
    /// response. Until then they are forwarded unread.
    pub rewritten: bool,
    /// The upstream continues something else than the client has asked for.
    pub renamed: bool,
    /// More than one call was made.
    pub continued: bool,
    offset: u64,
    width: u64,
    /// The current call has reported finished items.
    itemized: bool,
    pub open: BTreeMap<u64, String>,
    pub calls: Vec<Call>,
    /// The client answers calls within this response.
    pub answers: bool,
    pub usage: Option<Value>,
    pub measured: bool,
    pub steer: Option<Steer>,
}

/// The parts of an event that change the state of a response.
#[derive(Deserialize)]
pub(super) struct Observed<'a> {
    pub sequence_number: Option<i64>,
    pub output_index: Option<u64>,
    #[serde(borrow)]
    pub item: Option<&'a RawValue>,
    #[serde(borrow)]
    pub response: Option<&'a RawValue>,
}

impl Response {
    pub fn new(create: Create, body: Bytes, slot: Slot, segment: Segment) -> Self {
        let asynchronous = asynchronous(&create.fields);
        Self {
            model: create.model,
            previous: create.previous,
            conversation: names_conversation(&create.fields),
            permits: create.permits,
            rewritten: !asynchronous.is_empty(),
            renamed: false,
            asynchronous,
            origin: create.origin,
            segment: Some(segment),
            slot,
            id: String::new(),
            snapshot: Value::Null,
            sequence: -1,
            continued: false,
            offset: 0,
            width: 0,
            itemized: false,
            open: BTreeMap::new(),
            calls: Vec::new(),
            answers: false,
            usage: None,
            measured: true,
            steer: None,
            sent: body.clone(),
            body,
        }
    }

    pub fn next_sequence(&mut self) -> i64 {
        self.sequence += 1;
        self.sequence
    }

    pub fn added(&mut self, index: u64, item: &RawValue) {
        let index = index + self.offset;
        self.width = self.width.max(index + 1);
        if let Some(id) = Item::read(item).and_then(Item::into_id) {
            self.open.insert(index, id);
        }
    }

    pub fn finished(&mut self, index: Option<u64>, item: &RawValue) {
        self.slot.add(index.map(|index| (index, item)));
        self.itemized = true;
        if let Some(index) = index {
            let index = index + self.offset;
            self.width = self.width.max(index + 1);
            self.open.remove(&index);
        }
        self.observe(item);
    }

    fn observe(&mut self, item: &RawValue) {
        let call = Item::read(item).and_then(|item| Call::read(item, &self.asynchronous));
        self.calls.extend(call);
    }

    /// The current call is over. Without events, only its last one has items.
    pub fn end(&mut self, output: Items) {
        if !self.itemized {
            for (index, item) in (self.offset..).zip(&output) {
                self.width = self.width.max(index + 1);
                self.observe(item);
            }
        }
        self.slot.end(output);
    }

    /// An event of the current call as part of the whole response.
    pub fn rewrite(&mut self, data: &[u8]) -> Option<Value> {
        let mut event: Value = serde_json::from_slice(data).ok()?;
        if let Some(index) = event["output_index"].as_u64() {
            event["output_index"] = (index + self.offset).into();
        }
        if event["response_id"].is_string() {
            event["response_id"] = self.id.as_str().into();
        }
        if let Some(response) = event.get_mut("response").filter(|r| r.is_object()) {
            self.identify(response);
            if let Some(Value::Array(output)) = response.get_mut("output") {
                output.iter_mut().for_each(|item| self.mark(item));
            }
        }
        if let Some(item) = event.get_mut("item") {
            self.mark(item);
        }
        Some(event)
    }

    fn identify(&self, response: &mut Value) {
        response["id"] = self.id.as_str().into();
        response["previous_response_id"] = self.previous.as_deref().into();
    }

    fn mark(&self, item: &mut Value) {
        let name = item.get("name").and_then(Value::as_str);
        if name.is_some_and(|name| self.asynchronous.iter().any(|n| n == name)) {
            item["async"] = true.into();
        }
    }

    /// The final state for the client, which sees one response.
    pub fn report(&self, response: &mut Value, status: &str) {
        self.identify(response);
        response["status"] = status.into();
        response["output"] = self.output();
        response["usage"] = match &self.usage {
            Some(usage) if self.measured => usage.clone(),
            _ => Value::Null,
        };
    }

    fn output(&self) -> Value {
        let items = self.slot.output();
        let items = items.iter().map(|item| {
            let mut item = serde_json::from_str(item.get()).unwrap_or_default();
            self.mark(&mut item);
            item
        });
        items.collect()
    }

    /// Move on to the next call, which carries the accepted input.
    pub fn advance(&mut self) {
        self.offset = self.width;
        self.itemized = false;
        self.answers = false;
        self.continued = true;
        self.rewritten = true;
    }

    pub fn measure(&mut self, usage: &Value) {
        if !usage.is_object() {
            self.measured = false;
        } else if let Some(total) = &mut self.usage {
            add(total, usage);
        } else {
            self.usage = Some(usage.clone());
        }
    }
}

fn add(total: &mut Value, next: &Value) {
    match (total, next) {
        (Value::Object(total), Value::Object(next)) => {
            for (key, value) in next {
                match total.get_mut(key) {
                    Some(total) => add(total, value),
                    None => {
                        total.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (total @ Value::Number(_), Value::Number(next)) => {
            if let (Some(a), Some(b)) = (total.as_u64(), next.as_u64()) {
                *total = a.saturating_add(b).into();
            }
        }
        (total @ Value::Null, next) => total.clone_from(next),
        _ => {}
    }
}

fn names_conversation(fields: &Fields) -> bool {
    fields
        .get("conversation")
        .is_some_and(|v| v.get() != "null")
}

pub(super) fn is_stored(fields: &Fields) -> bool {
    fields.get("store").is_none_or(|v| v.get() != "false")
}

fn asynchronous(fields: &Fields) -> Vec<String> {
    #[derive(Deserialize)]
    struct Tool {
        name: Option<String>,
        #[serde(rename = "async")]
        asynchronous: Option<bool>,
    }
    let tools = fields.get("tools").filter(|v| v.get().contains("async"));
    let tools = tools.and_then(|v| serde_json::from_str::<Vec<Tool>>(v.get()).ok());
    let tools = tools.into_iter().flatten();
    tools
        .filter(|tool| tool.asynchronous == Some(true))
        .filter_map(|tool| tool.name)
        .collect()
}

/// A request like the first one, with another input.
pub(super) fn follow(mut fields: Fields, input: &Items) -> Fields {
    fields.remove("previous_response_id");
    fields.insert("input".into(), raw(input));
    fields
}
