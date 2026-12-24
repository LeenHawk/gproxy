//! OpenAI conversations kept by the gateway, for callers without an upstream
//! that offers them. Responses requests are expanded before a target is
//! chosen, so they never carry reasoning that only its issuer can read.
use super::{
    exchange::{buffer, invalid},
    now_ms,
    records::{Records, Stamp, json},
};
use crate::{
    Error, Resource,
    convert::state::StateError,
    resource,
    transport::{Body, Request, Response},
};
use http::{Method, StatusCode, header::CONTENT_LENGTH};
use record::{Conversation, Fields, Items, raw};
use serde::Deserialize;
use serde_json::{json as object, value::RawValue};
use std::collections::BTreeMap;

mod record;
mod turn;

pub(super) use turn::Turn;

const KIND: &str = "conversation";
const PREFIX: &str = "conv_gw_";
const ATTEMPTS: usize = 8;
/// OpenAI's limits.
const MAX_ADDED: usize = 20;
const MAX_PAGE: usize = 100;

type Metadata = BTreeMap<String, String>;

fn not_found() -> Error {
    Error::Resource(resource::Error::NotFound)
}

async fn load(records: &Records, id: &str) -> Result<(Conversation, Stamp), Error> {
    for _ in 1..ATTEMPTS {
        match records.get(KIND, id).await {
            // A faster writer may have replaced the parts being read.
            Err(Error::State(StateError::Expired)) => {}
            found => return found?.ok_or_else(not_found),
        }
    }
    records.get(KIND, id).await?.ok_or_else(not_found)
}

/// Apply a change to the latest version. The change runs again if another
/// request was faster, and fails if it no longer applies.
async fn edit<T>(
    records: &Records,
    id: &str,
    change: impl Fn(&mut Conversation) -> Result<T, Error>,
) -> Result<T, Error> {
    for _ in 0..ATTEMPTS {
        let (mut conversation, stamp) = load(records, id).await?;
        let result = change(&mut conversation)?;
        match records.put(KIND, id, Some(&stamp), &conversation).await {
            Ok(_) => return Ok(result),
            Err(Error::State(StateError::Conflict)) => {}
            Err(error) => return Err(error),
        }
    }
    Err(Error::State(StateError::Conflict))
}

pub(super) async fn create(records: Records, mut request: Request) -> Result<Response, Error> {
    #[derive(Default, Deserialize)]
    struct Fields {
        items: Option<Items>,
        metadata: Option<Metadata>,
    }
    let bytes = body(&mut request, records.limit).await?;
    let fields: Fields = if bytes.is_empty() {
        Fields::default()
    } else {
        parse(&bytes)?
    };
    let items = fields.items.unwrap_or_default();
    let metadata = fields.metadata.unwrap_or_default();
    check_items(&items)?;
    check_metadata(&metadata)?;
    let mut conversation = Conversation::new(now_ms() / 1000, metadata);
    conversation.append(&items)?;
    let id = format!("{PREFIX}{}", super::new_id());
    records.put(KIND, &id, None, &conversation).await?;
    json(StatusCode::OK, &conversation.public(&id))
}

pub(super) async fn manage(records: Records, mut request: Request) -> Result<Response, Error> {
    let path = std::mem::take(&mut request.path);
    let (_, path) = path.rsplit_once("/conversations/").ok_or_else(not_found)?;
    let path: Vec<_> = path.split('/').collect();
    let id = path[0];
    if !id.starts_with(PREFIX) {
        return Err(not_found());
    }
    match (&request.method, &path[1..]) {
        (&Method::GET, []) => {
            let (conversation, _) = load(&records, id).await?;
            json(StatusCode::OK, &conversation.public(id))
        }
        (&Method::POST, []) => {
            #[derive(Deserialize)]
            struct Fields {
                metadata: Option<Metadata>,
            }
            let fields: Fields = parse(&body(&mut request, records.limit).await?)?;
            let metadata = fields.metadata.unwrap_or_default();
            check_metadata(&metadata)?;
            let updated = edit(&records, id, |conversation| {
                conversation.metadata.clone_from(&metadata);
                Ok(conversation.public(id))
            });
            json(StatusCode::OK, &updated.await?)
        }
        (&Method::DELETE, []) => {
            remove(&records, id).await?;
            json(
                StatusCode::OK,
                &object!({"id": id, "object": "conversation.deleted", "deleted": true}),
            )
        }
        (&Method::GET, ["items"]) => {
            let page = Page::read(request.query.as_deref())?;
            let (conversation, _) = load(&records, id).await?;
            json(StatusCode::OK, &page.of(&conversation)?)
        }
        (&Method::POST, ["items"]) => {
            #[derive(Deserialize)]
            struct Fields {
                items: Items,
            }
            let fields: Fields = parse(&body(&mut request, records.limit).await?)?;
            check_items(&fields.items)?;
            let limit = records.limit;
            let added = edit(&records, id, |conversation| {
                let start = conversation.items.len();
                conversation.append(&fields.items)?;
                if conversation.bytes() > limit {
                    return Err(too_long());
                }
                let added = &conversation.items[start..];
                let added: Result<Vec<_>, _> = added.iter().map(|entry| entry.public()).collect();
                Ok(list(added?, false))
            });
            json(StatusCode::OK, &added.await?)
        }
        (&Method::GET, ["items", item]) => {
            let (conversation, _) = load(&records, id).await?;
            let entry = conversation.items.iter().find(|entry| entry.id == *item);
            json(StatusCode::OK, &entry.ok_or_else(not_found)?.public()?)
        }
        (&Method::DELETE, ["items", item]) => {
            let deleted = edit(&records, id, |conversation| {
                conversation.delete(item)?;
                Ok(conversation.public(id))
            });
            json(StatusCode::OK, &deleted.await?)
        }
        _ => Err(invalid("path", "unknown conversation operation")),
    }
}

/// Unlike an edit, this wins over a turn that finishes at the same time.
async fn remove(records: &Records, id: &str) -> Result<(), Error> {
    for _ in 0..ATTEMPTS {
        let (_, stamp) = load(records, id).await?;
        match records.remove(KIND, id, &stamp).await {
            Err(Error::State(StateError::Conflict)) => {}
            result => return result,
        }
    }
    Err(Error::State(StateError::Conflict))
}

/// Replace a gateway conversation with its items. Everything else is left for
/// an upstream to resolve.
pub(super) async fn expand(
    records: Records,
    request: &mut Request,
    resources: &mut Vec<Resource>,
) -> Result<Option<Turn>, Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Reference {
        Id(String),
        Object { id: String },
    }
    #[derive(Deserialize)]
    struct Named {
        conversation: Option<Reference>,
    }
    let Body::Complete(bytes) = &mut request.body else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    let id = match parse::<Named>(bytes)?.conversation {
        Some(Reference::Id(id) | Reference::Object { id }) if id.starts_with(PREFIX) => id,
        _ => return Ok(None),
    };
    let mut fields: Fields = parse(bytes)?;
    let present = |name: &str| fields.get(name).is_some_and(|v| v.get() != "null");
    if present("previous_response_id") {
        return Err(invalid(
            "previous_response_id",
            "cannot be combined with conversation",
        ));
    }
    let input = input(fields.remove("input"))?;
    for item in &input {
        record::check(item)?;
    }
    let (conversation, _) = load(&records, &id).await?;
    let mut items = conversation.replay()?;
    items.extend(input.iter().cloned());
    fields.remove("conversation");
    fields.insert("input".into(), raw(&items)?);
    let expanded = serde_json::to_vec(&fields).map_err(|_| Error::Unavailable)?;
    if expanded.len() > records.limit {
        return Err(too_long());
    }
    *bytes = expanded.into();
    request.headers.remove(CONTENT_LENGTH);
    resources.retain(|r| !matches!(r, Resource::Conversation(named) if *named == id));
    // Counting tokens or compacting reads a conversation without extending it.
    let generates = request.path.trim_end_matches('/').ends_with("/responses");
    Ok(generates.then(|| Turn::new(records, id, conversation.revision, input)))
}

fn too_long() -> Error {
    invalid("conversation", "the conversation is too long")
}

fn input(field: Option<Box<RawValue>>) -> Result<Items, Error> {
    let Some(field) = field else {
        return Ok(Vec::new());
    };
    match field.get().as_bytes().first() {
        Some(b'n') => Ok(Vec::new()),
        Some(b'"') => Ok(vec![raw(&object!({
            "type": "message",
            "role": "user",
            "content": field,
        }))?]),
        _ => serde_json::from_str(field.get())
            .map_err(|_| invalid("input", "expected a string or an array")),
    }
}

async fn body(request: &mut Request, limit: usize) -> Result<bytes::Bytes, Error> {
    buffer(request, limit).await?;
    match &request.body {
        Body::Complete(bytes) => Ok(bytes.clone()),
        Body::Stream(_) => Err(Error::Unavailable),
    }
}

fn parse<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, Error> {
    serde_json::from_slice(bytes).map_err(|_| invalid("body", "invalid conversation fields"))
}

/// No upstream checks these before they become part of later requests.
fn check_items(items: &Items) -> Result<(), Error> {
    use crate::wire::openai::responses::input::InputItem;
    if items.len() > MAX_ADDED {
        return Err(invalid("items", "at most 20 items can be added at a time"));
    }
    for item in items {
        serde_json::from_str::<InputItem>(item.get())
            .map_err(|_| invalid("items", "not a Responses input item"))?;
        record::check(item)?;
    }
    Ok(())
}

fn check_metadata(metadata: &Metadata) -> Result<(), Error> {
    let fits = |(key, value): (&String, &String)| {
        key.chars().count() <= 64 && value.chars().count() <= 512
    };
    if metadata.len() > 16 || !metadata.iter().all(fits) {
        return Err(invalid(
            "metadata",
            "expected up to 16 pairs with keys of 64 and values of 512 characters",
        ));
    }
    Ok(())
}

struct Page {
    after: Option<String>,
    limit: usize,
    ascending: bool,
}

impl Page {
    fn read(query: Option<&str>) -> Result<Self, Error> {
        let mut page = Self {
            after: None,
            limit: 20,
            ascending: false,
        };
        for (name, value) in form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            match name.as_ref() {
                "after" => page.after = Some(value.into_owned()),
                "limit" => {
                    let limit = value.parse().ok();
                    page.limit = limit
                        .filter(|n| (1..=MAX_PAGE).contains(n))
                        .ok_or_else(|| invalid("limit", "expected a number from 1 to 100"))?;
                }
                "order" => {
                    page.ascending = match value.as_ref() {
                        "asc" => true,
                        "desc" => false,
                        _ => return Err(invalid("order", "expected asc or desc")),
                    }
                }
                _ => {}
            }
        }
        Ok(page)
    }

    fn of(&self, conversation: &Conversation) -> Result<serde_json::Value, Error> {
        let mut entries: Vec<_> = conversation.items.iter().collect();
        if !self.ascending {
            entries.reverse();
        }
        let start = match &self.after {
            Some(after) => {
                let found = entries.iter().position(|entry| entry.id == *after);
                found.ok_or_else(|| invalid("after", "no such item in the conversation"))? + 1
            }
            None => 0,
        };
        let rest = &entries[start..];
        let shown = &rest[..rest.len().min(self.limit)];
        let data: Result<Vec<_>, _> = shown.iter().map(|entry| entry.public()).collect();
        Ok(list(data?, rest.len() > shown.len()))
    }
}

fn list(data: Vec<serde_json::Value>, has_more: bool) -> serde_json::Value {
    let id = |item: Option<&serde_json::Value>| {
        item.map_or_else(|| "".into(), |item| item["id"].clone())
    };
    object!({
        "object": "list",
        "first_id": id(data.first()),
        "last_id": id(data.last()),
        "has_more": has_more,
        "data": data,
    })
}
