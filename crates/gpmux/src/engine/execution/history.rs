//! Responses continuation for turns the upstream does not remember. A turn is
//! kept as native JSON once it has finished, before its last event is
//! delivered. A later request becomes self-contained before it is sent, so
//! passthrough and conversions need no history of their own.
use super::now_ms;
use crate::{
    Error, StateError,
    api::invalid,
    convert::{
        codec::{Event, Framing, Records},
        state::{Block, Replay, issued_at},
    },
    engine::{Target, metering::Format, upstream},
    transport::{Body, Request, Response, StreamError},
};
use bytes::Bytes;
use http::header::CONTENT_LENGTH;
use serde::{Deserialize, Serialize};
use serde_json::{
    json,
    value::{RawValue, to_raw_value},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use web_time::SystemTime;

const MAX_TURNS: usize = 1024;

type Fields = BTreeMap<String, Box<RawValue>>;
type Items = Vec<Box<RawValue>>;

/// Only what this turn added. The ancestors are ordered from the oldest.
#[derive(Serialize, Deserialize)]
struct Record {
    ancestors: Vec<String>,
    issuer: Option<Issuer>,
    input: Items,
    output: Items,
    #[serde(default)]
    response: Option<Fields>,
    replay: Vec<Block>,
    expires_at_ms: i64,
}

/// Signatures and encrypted reasoning only go back to where they came from.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Issuer {
    provider: String,
    credential: String,
    model: Option<String>,
    dialect: String,
    #[serde(default)]
    operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rewritten: Option<String>,
}

impl Issuer {
    pub(super) fn of(target: &Target) -> Self {
        Self {
            provider: target.provider.clone(),
            credential: target.credential_id.clone(),
            model: target.model.clone(),
            dialect: target.operation.dialect().as_str().into(),
            operation: Some(target.operation.kind().as_str().into()),
            rewritten: None,
        }
    }

    // Earlier Responses records predate the operation field.
    pub(super) fn matches(&self, target: &Target, operation: crate::protocol::Operation) -> bool {
        self.provider == target.provider
            && self.credential == target.credential_id
            && self.model == target.model
            && self.dialect == operation.dialect().as_str()
            && self.operation.as_deref().unwrap_or("generate_content") == operation.kind().as_str()
    }

    pub(super) fn dispatched(&mut self, target: &Target) {
        if self.model != target.model {
            self.rewritten.clone_from(&target.model);
        }
    }

    pub(super) fn verify(&self, dispatched: &Target) -> Result<(), Error> {
        if self.rewritten.as_ref().or(self.model.as_ref()) != dispatched.model.as_ref() {
            return Err(Error::Rewrite(
                "cannot send signed history to a different model".into(),
            ));
        }
        Ok(())
    }
}

/// Turns of one connection that the caller asked not to store.
#[derive(Clone)]
pub(super) struct Local(Arc<Mutex<Kept>>);

struct Kept {
    records: VecDeque<(String, Arc<Record>, usize)>,
    bytes: usize,
    limit: usize,
}

impl Local {
    pub fn new(limit: usize) -> Self {
        Self(Arc::new(Mutex::new(Kept {
            records: VecDeque::new(),
            bytes: 0,
            limit,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self, id: &str) -> Option<Arc<Record>> {
        let kept = self.lock();
        let (_, record, _) = kept.records.iter().find(|(key, ..)| key == id)?;
        (record.expires_at_ms > now_ms()).then(|| record.clone())
    }

    fn put(&self, id: String, record: Record) {
        let size = record.bytes();
        let mut kept = self.lock();
        kept.bytes += size;
        kept.records.push_back((id, Arc::new(record), size));
        while kept.bytes > kept.limit || kept.records.len() > MAX_TURNS {
            let Some((_, _, size)) = kept.records.pop_front() else {
                break;
            };
            kept.bytes -= size;
        }
    }

    pub fn forget(&self, id: &str) {
        let mut kept = self.lock();
        if let Some(index) = kept.records.iter().position(|(key, ..)| key == id)
            && let Some((_, _, size)) = kept.records.remove(index)
        {
            kept.bytes -= size;
        }
    }
}

/// Where the turns of one caller are kept.
#[derive(Clone)]
pub(super) struct Archive {
    pub records: super::records::Records,
    pub local: Option<Local>,
}

impl Archive {
    pub(super) async fn retrieve(&self, id: &str) -> Result<Response, Error> {
        let (record, _) = self
            .records
            .get::<Record>("history", id)
            .await?
            .ok_or(Error::Resource(crate::resource::Error::NotFound))?;
        let mut fields = record.response.ok_or(Error::State(StateError::Missing))?;
        fields.insert("output".into(), raw(&record.output)?);
        super::records::json(http::StatusCode::OK, &fields)
    }

    pub(super) async fn delete(&self, id: &str) -> Result<(), Error> {
        let (_, stamp) = self
            .records
            .get::<serde::de::IgnoredAny>("history", id)
            .await?
            .ok_or(Error::Resource(crate::resource::Error::NotFound))?;
        self.records.remove("history", id, &stamp).await
    }

    /// None if an upstream has to resolve the ID. Another caller's ID looks
    /// like one that never existed.
    async fn load(&self, id: &str) -> Result<Option<History>, Error> {
        let local = |id: &str| self.local.as_ref()?.get(id);
        let (last, unsaved) = match (local(id), issued_at(id)) {
            (Some(record), _) => (record, true),
            (None, None) => return Ok(None),
            (None, Some(issued)) => {
                let missing = if issued + self.records.ttl < SystemTime::now() {
                    StateError::Expired
                } else {
                    StateError::Missing
                };
                let found = self.read(&[id]).await?.pop().flatten();
                (found.ok_or(Error::State(missing))?, false)
            }
        };
        if last.ancestors.len() >= MAX_TURNS - 1 {
            return Err(invalid(
                "previous_response_id",
                "too many continuation turns",
            ));
        }
        let mut turns: Vec<_> = last
            .ancestors
            .iter()
            .map(|id| (id.clone(), local(id)))
            .collect();
        let absent: Vec<_> = turns
            .iter()
            .filter(|(_, record)| record.is_none())
            .map(|(id, _)| id.as_str())
            .collect();
        let mut stored = self.read(&absent).await?.into_iter();
        let mut history = History {
            turns: Vec::with_capacity(turns.len() + 1),
        };
        for (id, found) in turns.drain(..) {
            let unsaved = found.is_some();
            // A gap would change the conversation without notice.
            let record = found.or_else(|| stored.next().flatten());
            let record = record.ok_or(Error::State(StateError::Expired))?;
            history.turns.push(Past {
                id,
                record,
                unsaved,
            });
        }
        history.turns.push(Past {
            id: id.to_owned(),
            record: last,
            unsaved,
        });
        if history.bytes() > self.records.limit {
            return Err(invalid(
                "previous_response_id",
                "the conversation is too long to be continued",
            ));
        }
        Ok(Some(history))
    }

    async fn read(&self, ids: &[&str]) -> Result<Vec<Option<Arc<Record>>>, Error> {
        let values = self.records.get_many::<Record>("history", ids).await?;
        let now = now_ms();
        Ok(values
            .into_iter()
            .map(|r| r.filter(|r| r.expires_at_ms > now).map(Arc::new))
            .collect())
    }

    async fn write(&self, id: &str, record: &Record) -> Result<(), Error> {
        let left = record.expires_at_ms - now_ms();
        if left <= 0 {
            return Err(Error::State(StateError::Expired));
        }
        let mut records = self.records.clone();
        records.ttl = Duration::from_millis(left as u64);
        records.put("history", id, None, record).await.map(drop)
    }
}

struct Past {
    id: String,
    record: Arc<Record>,
    /// Only this connection has it.
    unsaved: bool,
}

struct History {
    turns: Vec<Past>,
}

impl Record {
    fn bytes(&self) -> usize {
        self.input
            .iter()
            .chain(&self.output)
            .map(|item| item.get().len())
            .sum::<usize>()
            + self
                .replay
                .iter()
                .map(|b| b.item.len() + b.content.len())
                .sum::<usize>()
            + self.ancestors.iter().map(String::len).sum::<usize>()
    }
}
impl History {
    fn bytes(&self) -> usize {
        self.turns.iter().map(|t| t.record.bytes()).sum()
    }

    /// A native upstream rejects reasoning that it cannot verify.
    fn items(&self, target: &Target, native: bool) -> Items {
        let mut items = Vec::new();
        for Past { record, .. } in &self.turns {
            let own = record
                .issuer
                .as_ref()
                .is_some_and(|issuer| issuer.matches(target, target.operation));
            items.extend(record.input.iter().cloned());
            let output = record.output.iter();
            items.extend(output.filter(|item| !native || usable(item, own)).cloned());
        }
        items
    }

    fn replay(&self, target: &Target) -> Replay {
        let records = self.turns.iter().map(|turn| &turn.record);
        Replay::new(
            records
                .filter(|record| {
                    record
                        .issuer
                        .as_ref()
                        .is_some_and(|issuer| issuer.matches(target, target.operation))
                })
                .flat_map(|record| record.replay.iter().cloned()),
        )
    }
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    encrypted_content: Option<String>,
}

fn usable(item: &RawValue, own: bool) -> bool {
    match serde_json::from_str::<Head>(item.get()) {
        Ok(head) => match head.kind.as_deref() {
            Some("reasoning") => own && head.encrypted_content.is_some(),
            Some("compaction") => own,
            _ => true,
        },
        Err(_) => true,
    }
}

/// The continuation of one Responses request.
pub(super) struct Thread {
    archive: Archive,
    history: Option<History>,
    /// False if an upstream holds the turns before this one.
    whole: bool,
    store: bool,
    generates: bool,
    pending: Slot,
}

/// Lets a connection finish a turn that it interrupted itself.
pub(super) type Slot = Arc<Mutex<Option<Pending>>>;

impl Thread {
    pub(super) fn verify(&self, planned: &Target, dispatched: &Target) -> Result<(), Error> {
        if let Some(history) = &self.history {
            for turn in &history.turns {
                let record = &turn.record;
                if let Some(issuer) = &record.issuer
                    && issuer.matches(planned, planned.operation)
                    && let Err(mismatch) = issuer.verify(dispatched)
                    && (!record.replay.is_empty()
                        || planned.operation.dialect() == crate::protocol::Dialect::OpenAiResponses
                            && record
                                .output
                                .iter()
                                .any(|v| usable(v, true) && !usable(v, false)))
                {
                    return Err(mismatch);
                }
            }
        }
        Ok(())
    }

    pub fn saved_items(&self) -> impl Iterator<Item = &RawValue> {
        self.history
            .iter()
            .flat_map(|h| &h.turns)
            .flat_map(|turn| turn.record.input.iter().chain(&turn.record.output))
            .map(Box::as_ref)
    }

    pub fn has_history(&self) -> bool {
        self.history.is_some()
    }

    pub async fn open(
        archive: Archive,
        previous: Option<&str>,
        store: bool,
        generates: bool,
        pending: Slot,
    ) -> Result<Self, Error> {
        let history = match previous {
            Some(id) => archive.load(id).await?,
            None => None,
        };
        // A later turn may request storage, but that cannot grant permission
        // to persist an earlier connection-only input as part of its history.
        let store = store
            && !history
                .as_ref()
                .is_some_and(|h| h.turns.iter().any(|t| t.unsaved));
        Ok(Self {
            archive,
            whole: previous.is_none() || history.is_some(),
            history,
            store,
            generates,
            pending,
        })
    }

    /// Whether the previous response has to be resolved by its upstream.
    pub fn pinned(&self) -> bool {
        !self.whole
    }

    /// Replace the reference to earlier turns with their items. A native
    /// request without one is left untouched.
    pub fn prepare(
        &self,
        request: &mut Request,
        target: &Target,
        native: bool,
    ) -> Result<Option<Replay>, Error> {
        let history = self.history.as_ref();
        // An upstream that stores its own responses can continue them itself.
        let kept = if self.store {
            !native
        } else {
            self.archive.local.is_some()
        };
        let kept = kept && self.generates && self.whole;
        *lock(&self.pending) = None;
        if history.is_none() && !kept {
            return Ok(None);
        }
        let Body::Complete(bytes) = &mut request.body else {
            return Err(invalid("body", "expected a complete JSON body"));
        };
        let mut fields: Fields =
            serde_json::from_slice(bytes).map_err(|_| invalid("body", "invalid JSON"))?;
        let input = input(fields.remove("input"))?;
        if let Some(history) = history {
            if fields
                .get("conversation")
                .is_some_and(|v| v.get() != "null")
            {
                return Err(invalid(
                    "conversation",
                    "cannot be combined with previous_response_id",
                ));
            }
            if !self.store {
                fields.insert("store".into(), raw(&false)?);
            }
            let mut items = history.items(target, native);
            items.extend(input.iter().cloned());
            fields.remove("previous_response_id");
            fields.insert("input".into(), raw(&items)?);
            *bytes = serde_json::to_vec(&fields)
                .map_err(|_| Error::Unavailable)?
                .into();
            if bytes.len() > self.archive.records.limit {
                return Err(Error::Limit);
            }
            request.headers.remove(CONTENT_LENGTH);
        }
        let replay = history.map_or_else(Replay::default, |h| h.replay(target));
        if kept {
            *lock(&self.pending) =
                Some(self.pending(Some(Issuer::of(target)), input, replay.clone(), self.store));
        }
        Ok(Some(replay))
    }

    /// Keep the input of a request that asks for no generation.
    pub async fn warm(&self, body: &Bytes, response: &[u8]) -> Result<(), Error> {
        let mut fields: Fields =
            serde_json::from_slice(body).map_err(|_| invalid("body", "invalid JSON"))?;
        let input = input(fields.remove("input"))?;
        let pending = self.pending(None, input, Replay::default(), false);
        pending.commit(response).await
    }

    fn pending(
        &self,
        issuer: Option<Issuer>,
        input: Items,
        replay: Replay,
        store: bool,
    ) -> Pending {
        let past = self.history.iter().flat_map(|h| &h.turns);
        let ttl = self.archive.records.ttl.as_millis() as i64;
        let expires_at_ms = past
            .clone()
            .map(|turn| turn.record.expires_at_ms)
            .fold(now_ms().saturating_add(ttl), i64::min);
        Pending {
            archive: self.archive.clone(),
            record: Record {
                ancestors: past.map(|turn| turn.id.clone()).collect(),
                issuer,
                input,
                output: Vec::new(),
                response: None,
                replay: Vec::new(),
                expires_at_ms,
            },
            replay,
            store,
        }
    }

    /// Commit a finished turn before the client learns that it has finished.
    /// A turn that breaks off leaves nothing behind.
    pub async fn watch(&self, target: &Target, mut response: Response) -> Result<Response, Error> {
        {
            let mut slot = lock(&self.pending);
            let Some(pending) = slot.as_mut() else {
                return Ok(response);
            };
            if let Some(issuer) = &mut pending.record.issuer {
                issuer.dispatched(target);
            }
        }
        let limit = self.archive.records.limit;
        if upstream::format(&response.headers) != Format::Sse {
            super::exchange::collect(&mut response, limit).await?;
            let pending = lock(&self.pending).take();
            let body = match &response.body {
                Body::Complete(bytes) => bytes.clone(),
                Body::Stream(_) => Bytes::new(),
            };
            if let Some(pending) = pending {
                pending.commit(&body).await?;
            }
            return Ok(response);
        }
        let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
        let records = Records::new(body, limit);
        response.headers.remove(CONTENT_LENGTH);
        response.body = Body::Stream(Box::pin(futures_util::stream::try_unfold(
            (records, self.pending.clone()),
            |(mut records, slot)| async move {
                let Some(record) = records.next(Framing::Sse).await? else {
                    return Ok(None);
                };
                let record = finish(record, &slot).await?;
                Ok(Some((record, (records, slot))))
            },
        )));
        Ok(response)
    }
}

fn lock(slot: &Slot) -> MutexGuard<'_, Option<Pending>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn take(slot: &Slot) -> Option<Pending> {
    lock(slot).take()
}

#[derive(Deserialize)]
struct Terminal<'a> {
    #[serde(borrow)]
    response: &'a RawValue,
}

async fn finish(record: Bytes, slot: &Slot) -> Result<Bytes, StreamError> {
    let Some(event) = Event::parse(&record) else {
        return Ok(record);
    };
    if !matches!(
        event_type(&event).as_deref(),
        Some("response.completed" | "response.incomplete")
    ) {
        return Ok(record);
    }
    let Some(pending) = take(slot) else {
        return Ok(record);
    };
    let terminal: Terminal =
        serde_json::from_slice(&event.data).map_err(|e| StreamError::Processing(Box::new(e)))?;
    if let Err(error) = pending.commit(terminal.response.get().as_bytes()).await {
        tracing::error!(%error, "response not stored");
        let mut event: serde_json::Value = serde_json::from_slice(&event.data)
            .map_err(|e| StreamError::Processing(Box::new(e)))?;
        fail(&mut event);
        return Ok(format!("event: response.failed\ndata: {event}\n\n").into());
    }
    Ok(record)
}

/// The caller could not continue from an ID that is reported as completed.
pub(super) fn fail(event: &mut serde_json::Value) {
    event["type"] = "response.failed".into();
    event["response"]["status"] = "failed".into();
    event["response"]["error"] = json!({
        "code": "server_error",
        "message": "the response could not be stored",
    });
}

pub(super) fn event_type(event: &Event) -> Option<String> {
    #[derive(Deserialize)]
    struct Kind {
        #[serde(rename = "type")]
        kind: String,
    }
    event.name.clone().or_else(|| {
        let kind: Kind = serde_json::from_slice(&event.data).ok()?;
        Some(kind.kind)
    })
}

/// A turn whose output is still being delivered.
pub(super) struct Pending {
    archive: Archive,
    record: Record,
    replay: Replay,
    store: bool,
}

impl Pending {
    pub async fn commit(mut self, response: &[u8]) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Finished {
            id: String,
            status: Option<String>,
            #[serde(default)]
            output: Items,
        }
        let bytes = response;
        let response: Finished = serde_json::from_slice(response)
            .map_err(|_| crate::api::invalid_response("response", "not a Responses object"))?;
        if !matches!(
            response.status.as_deref(),
            None | Some("completed" | "incomplete")
        ) {
            return Ok(());
        }
        let whole = |item: &RawValue| {
            serde_json::from_str::<Head>(item.get()).is_ok_and(|head| {
                // The arguments of a truncated call are not complete.
                let call = head.kind.is_some_and(|kind| kind.ends_with("_call"));
                !call || head.status.as_deref() != Some("incomplete")
            })
        };
        self.record.output = response
            .output
            .into_iter()
            .filter(|item| whole(item))
            .collect();
        self.record.replay = self.replay.take();
        if self.record.bytes() > self.archive.records.limit {
            return Err(Error::Limit);
        }
        if self.store {
            let mut fields: Fields =
                serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
            fields.remove("output");
            self.record.response = Some(fields);
            self.archive.write(&response.id, &self.record).await
        } else {
            if let Some(local) = &self.archive.local {
                local.put(response.id, self.record);
            }
            Ok(())
        }
    }
}

fn input(field: Option<Box<RawValue>>) -> Result<Items, Error> {
    let Some(field) = field else {
        return Ok(Vec::new());
    };
    match field.get().as_bytes().first() {
        Some(b'n') => Ok(Vec::new()),
        Some(b'"') => Ok(vec![raw(&json!({
            "type": "message",
            "role": "user",
            "content": field,
        }))?]),
        _ => serde_json::from_str(field.get())
            .map_err(|_| invalid("input", "expected a string or an array")),
    }
}

fn raw(value: &impl Serialize) -> Result<Box<RawValue>, Error> {
    to_raw_value(value).map_err(|_| Error::Unavailable)
}
