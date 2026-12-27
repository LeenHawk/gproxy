//! Responses continuation for turns the upstream does not remember. A turn is
//! kept as native JSON once it has finished, before its last event is
//! delivered. A later request becomes self-contained before it is sent, so
//! passthrough and conversions need no history of their own.
//!
//! A connection can take several upstream calls for one response. They share
//! one [`Draft`], which becomes a single record however the response ends.
use super::{new_id, now_ms};
use crate::{
    Error, Resource, StateError,
    api::invalid,
    cache::{CasOutcome, Replacement, Version},
    convert::{
        codec::{Event, Framing, Records},
        state::{Block, Replay, issued_at, response_id},
    },
    engine::{
        Target,
        metering::Format,
        routing::{key, resource_key, unavailable},
        upstream,
    },
    protocol::{Dialect, Operation},
    transport::{Body, Request, Response, StreamError},
};
use bytes::Bytes;
use http::header::CONTENT_LENGTH;
use serde::{Deserialize, Serialize};
use serde_json::{
    Value, json,
    value::{RawValue, to_raw_value},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use web_time::SystemTime;

const MAX_TURNS: usize = 1024;

pub(super) type Fields = BTreeMap<String, Box<RawValue>>;
pub(super) type Items = Vec<Box<RawValue>>;

/// Only what this response added. The ancestors are ordered from the oldest.
#[derive(Serialize, Deserialize)]
#[serde(try_from = "Stored")]
pub(super) struct Record {
    ancestors: Vec<String>,
    /// The response before the oldest ancestor, if its upstream keeps that one.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    /// Earlier output of this response that `base` already has.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shown: Items,
    #[serde(serialize_with = "shared")]
    parts: Vec<Arc<Part>>,
    response: Option<Fields>,
    expires_at_ms: i64,
}

/// One upstream call, or input that no call has carried.
#[derive(Serialize, Deserialize)]
struct Part {
    /// None for input that was not sent to anyone.
    issuer: Option<Issuer>,
    input: Items,
    /// Items of an upstream that the input only names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    references: Vec<String>,
    output: Items,
    replay: Vec<Block>,
}

fn shared<S: serde::Serializer>(parts: &[Arc<Part>], serializer: S) -> Result<S::Ok, S::Error> {
    struct Shared<'a>(&'a Part);
    impl Serialize for Shared<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(serializer)
        }
    }
    serializer.collect_seq(parts.iter().map(|part| Shared(part)))
}

/// A record as read. Earlier ones have the fields of their only part inline.
#[derive(Deserialize)]
struct Stored {
    ancestors: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    base: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    shown: Option<Items>,
    #[serde(default, deserialize_with = "present")]
    parts: Option<Vec<Part>>,
    #[serde(default, deserialize_with = "present")]
    issuer: Option<Option<Issuer>>,
    #[serde(default, deserialize_with = "present")]
    input: Option<Items>,
    #[serde(default, deserialize_with = "present")]
    output: Option<Items>,
    #[serde(default, deserialize_with = "present")]
    replay: Option<Vec<Block>>,
    response: Option<Fields>,
    expires_at_ms: i64,
}

/// Unlike a missing field, null has to be a valid value.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl TryFrom<Stored> for Record {
    type Error = &'static str;

    fn try_from(stored: Stored) -> Result<Self, Self::Error> {
        let parts = match stored {
            Stored {
                parts: Some(parts),
                issuer: None,
                input: None,
                output: None,
                replay: None,
                ..
            } => parts,
            Stored {
                parts: None,
                base: None,
                shown: None,
                issuer: Some(issuer),
                input: Some(input),
                output: Some(output),
                replay: Some(replay),
                ..
            } => vec![Part {
                issuer,
                input,
                references: Vec::new(),
                output,
                replay,
            }],
            _ => return Err("incomplete or mixed history record"),
        };
        Ok(Self {
            ancestors: stored.ancestors,
            base: stored.base.flatten(),
            shown: stored.shown.unwrap_or_default(),
            parts: parts.into_iter().map(Arc::new).collect(),
            response: stored.response,
            expires_at_ms: stored.expires_at_ms,
        })
    }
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
    pub(super) fn matches(&self, target: &Target, operation: Operation) -> bool {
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
    turns: VecDeque<Unsaved>,
    bytes: usize,
    limit: usize,
}

struct Unsaved {
    /// None once a newer response has the ID. Later turns still build on it.
    id: Option<String>,
    /// Names the turn as an ancestor. Some upstreams use a response ID again.
    key: String,
    record: Arc<Record>,
    bytes: usize,
}

impl Local {
    pub fn new(limit: usize) -> Self {
        Self(Arc::new(Mutex::new(Kept {
            turns: VecDeque::new(),
            bytes: 0,
            limit,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn find(&self, matches: impl Fn(&Unsaved) -> bool) -> Option<(String, Arc<Record>)> {
        let kept = self.lock();
        let turn = kept.turns.iter().rev().find(|turn| matches(turn))?;
        (turn.record.expires_at_ms > now_ms()).then(|| (turn.key.clone(), turn.record.clone()))
    }

    fn put(&self, id: String, record: Record) {
        self.forget(&id);
        let bytes = record.bytes();
        let mut kept = self.lock();
        kept.bytes += bytes;
        kept.turns.push_back(Unsaved {
            id: Some(id),
            key: new_id(),
            record: Arc::new(record),
            bytes,
        });
        while kept.bytes > kept.limit || kept.turns.len() > MAX_TURNS {
            let Some(turn) = kept.turns.pop_front() else {
                break;
            };
            kept.bytes -= turn.bytes;
        }
    }

    /// The ID no longer leads to its turn.
    fn forget(&self, id: &str) {
        for turn in &mut self.lock().turns {
            turn.id.take_if(|known| known == id);
        }
    }
}

/// Where the turns of one caller are kept.
#[derive(Clone)]
pub(super) struct Archive {
    pub records: super::records::Records,
    pub local: Option<Local>,
}

/// Who can continue a response of this caller. Another caller's ID looks like
/// one that never existed.
pub(super) enum Holder {
    Gateway(Saved),
    /// With the credential that has it.
    Upstream(String),
    Nobody(StateError),
}

pub(super) struct Saved {
    /// Names the turn as an ancestor.
    key: String,
    record: Arc<Record>,
}

/// What an ID that an upstream issued stands for.
pub(super) enum Lead {
    Upstream(String),
    Copy(Alias, Version),
    Nothing,
}

/// The ID of an upstream's response that only the gateway can continue. The
/// record has an ID of its own: the upstream's can come back, and must not
/// change the ancestors of any other turn.
#[derive(Serialize, Deserialize)]
pub(super) struct Alias {
    record: String,
    credential: String,
}

/// The binding of an ID as this response found or left it. It changes hands
/// if a later response gets the same ID.
struct Claim {
    key: String,
    credential: String,
    version: Version,
}

impl Archive {
    pub(super) async fn retrieve(&self, id: &str) -> Result<Response, Error> {
        let Holder::Gateway(Saved { record, .. }) = self.holder(id).await? else {
            return Err(Error::Resource(crate::resource::Error::NotFound));
        };
        let fields = record.response.as_ref();
        let mut fields = fields.ok_or(Error::State(StateError::Missing))?.clone();
        let output: Vec<_> = record.output().collect();
        fields.insert("output".into(), raw(&output)?);
        super::records::json(http::StatusCode::OK, &fields)
    }

    pub(super) async fn delete(&self, id: &str) -> Result<(), Error> {
        type Any = serde::de::IgnoredAny;
        let missing = || Error::Resource(crate::resource::Error::NotFound);
        let kept = self.records.get::<Any>("history", id).await?;
        if let Some((_, stamp)) = kept {
            return self.records.remove("history", id, &stamp).await;
        }
        let Lead::Copy(alias, version) = self.lead(id).await? else {
            return Err(missing());
        };
        self.exchange(&self.alias(id), Some(version), None).await?;
        let kept = self.records.get::<Any>("history", &alias.record).await?;
        let (_, stamp) = kept.ok_or_else(missing)?;
        self.records.remove("history", &alias.record, &stamp).await
    }

    /// The form of an ID only decides where to look first. A gateway further
    /// upstream issues the same form.
    pub(super) async fn holder(&self, id: &str) -> Result<Holder, Error> {
        let issued = issued_at(id);
        if issued.is_some()
            && let Some(record) = self.read(&[id]).await?.pop().flatten()
        {
            let key = id.to_owned();
            return Ok(Holder::Gateway(Saved { key, record }));
        }
        let expired = match self.lead(id).await? {
            Lead::Upstream(credential) => return Ok(Holder::Upstream(credential)),
            Lead::Copy(Alias { record: key, .. }, _) => {
                if let Some(record) = self.read(&[&key]).await?.pop().flatten() {
                    return Ok(Holder::Gateway(Saved { key, record }));
                }
                true
            }
            Lead::Nothing => issued.is_some_and(|at| at + self.records.ttl < SystemTime::now()),
        };
        Ok(Holder::Nobody(if expired {
            StateError::Expired
        } else {
            StateError::Missing
        }))
    }

    /// A copy replaces the binding, so a binding beside it is from a later
    /// response. That one has to be from the same upstream.
    pub(super) async fn lead(&self, id: &str) -> Result<Lead, Error> {
        let keys: Vec<_> = self
            .binding(id)
            .into_iter()
            .chain([self.alias(id)])
            .collect();
        let found = self.records.cache.get_many(&keys).await;
        let mut found = found.map_err(unavailable)?.into_iter();
        let (Some(binding), Some(alias)) = (found.next(), found.next()) else {
            return Err(Error::Unavailable);
        };
        let alias = alias
            .map(|entry| {
                let alias = serde_json::from_slice::<Alias>(&entry.value);
                alias.map(|alias| (alias, entry.version))
            })
            .transpose()
            .map_err(|_| Error::Unavailable)?;
        match (binding, alias) {
            (Some(binding), alias) => {
                let credential =
                    String::from_utf8(binding.value).map_err(|_| Error::Unavailable)?;
                if alias.is_some_and(|(alias, _)| alias.credential != credential) {
                    return Err(Error::State(StateError::Conflict));
                }
                Ok(Lead::Upstream(credential))
            }
            (None, Some((alias, version))) => Ok(Lead::Copy(alias, version)),
            (None, None) => Ok(Lead::Nothing),
        }
    }

    fn binding(&self, id: &str) -> Option<String> {
        resource_key(&self.records.owner, &Resource::Response(id.to_owned()))
    }

    fn alias(&self, id: &str) -> String {
        key(&("response_copy", &self.records.owner, id))
    }

    /// Fails if anyone else was faster.
    async fn exchange(
        &self,
        key: &str,
        expected: Option<Version>,
        value: Option<Replacement>,
    ) -> Result<Option<Version>, Error> {
        let cache = &self.records.cache;
        match cache.compare_exchange(key, expected, value).await {
            Ok(CasOutcome::Applied(version)) => Ok(version),
            Ok(CasOutcome::Conflict) => Err(Error::State(StateError::Conflict)),
            Err(error) => Err(unavailable(error)),
        }
    }

    /// Take over the binding of a new response from any earlier one that had
    /// the same ID, which can still be about to end.
    async fn claim(&self, id: &str) -> Result<Claim, Error> {
        let conflict = || Error::State(StateError::Conflict);
        let Lead::Upstream(credential) = self.lead(id).await? else {
            return Err(conflict());
        };
        let key = self.binding(id).ok_or_else(conflict)?;
        let current = self.records.cache.get(&key).await.map_err(unavailable)?;
        let current = current.filter(|entry| entry.value == credential.as_bytes());
        let current = current.ok_or_else(conflict)?;
        let value = Replacement {
            value: current.value,
            ttl: self.records.ttl,
        };
        let version = self.exchange(&key, Some(current.version), Some(value));
        Ok(Claim {
            version: version.await?.ok_or(Error::Unavailable)?,
            credential,
            key,
        })
    }

    async fn release(&self, claim: &Claim) -> Result<(), Error> {
        let released = self.exchange(&claim.key, Some(claim.version), None);
        released.await.map(drop)
    }

    /// None if an upstream has to resolve the ID.
    async fn load(&self, id: &str) -> Result<Option<History>, Error> {
        let local = self.local.as_ref();
        let unsaved = local.and_then(|l| l.find(|turn| turn.id.as_deref() == Some(id)));
        let (key, last, mut unsaved) = match unsaved {
            Some((key, record)) => (key, record, true),
            None => match self.holder(id).await? {
                Holder::Gateway(Saved { key, record }) => (key, record, false),
                Holder::Upstream(_) => return Ok(None),
                Holder::Nobody(error) => return Err(Error::State(error)),
            },
        };
        if last.ancestors.len() >= MAX_TURNS - 1 {
            return Err(invalid(
                "previous_response_id",
                "too many continuation turns",
            ));
        }
        let mut records: Vec<_> = last
            .ancestors
            .iter()
            .map(|key| Some(local?.find(|turn| turn.key == *key)?.1))
            .collect();
        unsaved |= records.iter().any(Option::is_some);
        let absent = last.ancestors.iter().zip(&records);
        let absent: Vec<_> = absent
            .filter(|(_, record)| record.is_none())
            .map(|(id, _)| id.as_str())
            .collect();
        let mut stored = self.read(&absent).await?.into_iter();
        for record in records.iter_mut().filter(|record| record.is_none()) {
            *record = stored.next().flatten();
        }
        records.push(Some(last.clone()));
        // A gap would change the conversation without notice.
        let records: Option<Vec<_>> = records.into_iter().collect();
        let records = records.ok_or(Error::State(StateError::Expired))?;
        if records.iter().map(|r| r.bytes()).sum::<usize>() > self.records.limit {
            return Err(invalid(
                "previous_response_id",
                "the conversation is too long to be continued",
            ));
        }
        let mut ancestors = last.ancestors.clone();
        ancestors.push(key);
        let expires = records.iter().map(|record| record.expires_at_ms);
        let parts = records
            .iter()
            .flat_map(|record| record.parts.iter().cloned());
        Ok(Some(History {
            base: records[0].base.clone(),
            ancestors,
            turns: verified(parts),
            unsaved,
            expires_at_ms: expires.fold(self.expiry(), i64::min),
            tied: OnceLock::new(),
        }))
    }

    fn expiry(&self) -> i64 {
        now_ms().saturating_add(self.records.ttl.as_millis() as i64)
    }

    async fn read(&self, ids: &[&str]) -> Result<Vec<Option<Arc<Record>>>, Error> {
        let values = self.records.get_many::<Record>("history", ids).await?;
        let now = now_ms();
        Ok(values
            .into_iter()
            .map(|r| r.filter(|r| r.expires_at_ms > now).map(Arc::new))
            .collect())
    }

    async fn write(&self, id: &str, record: &Record, claim: Option<Claim>) -> Result<(), Error> {
        let left = record.expires_at_ms - now_ms();
        if left <= 0 {
            return Err(Error::State(StateError::Expired));
        }
        let ttl = Duration::from_millis(left as u64);
        let mut records = self.records.clone();
        records.ttl = ttl;
        let Some(claim) = claim else {
            return records.put("history", id, None, record).await.map(drop);
        };
        // From here on the ID leads nowhere, until it leads to the copy.
        self.release(&claim).await?;
        let old = match self.lead(id).await? {
            Lead::Nothing => None,
            Lead::Copy(old, version) if old.credential == claim.credential => Some(version),
            _ => return Err(Error::State(StateError::Conflict)),
        };
        let copy = response_id();
        let stamp = records.put("history", &copy, None, record).await?;
        let alias = Alias {
            record: copy,
            credential: claim.credential,
        };
        let value = serde_json::to_vec(&alias).map_err(|_| Error::Unavailable)?;
        let value = Replacement { value, ttl };
        let placed = self.exchange(&self.alias(id), old, Some(value)).await;
        if placed.is_err() {
            let _ = records.remove("history", &alias.record, &stamp).await;
        }
        placed.map(drop)
    }
}

impl Record {
    fn bytes(&self) -> usize {
        size(&self.shown)
            + self.parts.iter().map(|part| part.bytes()).sum::<usize>()
            + self.ancestors.iter().map(String::len).sum::<usize>()
    }

    /// What the client was given. Accepted input is not part of it.
    fn output(&self) -> impl Iterator<Item = &RawValue> {
        let parts = self.parts.iter().flat_map(|part| &part.output);
        self.shown.iter().chain(parts).map(Box::as_ref)
    }
}

fn size(items: &Items) -> usize {
    items.iter().map(|item| item.get().len()).sum()
}

impl Part {
    fn bytes(&self) -> usize {
        let replay = self.replay.iter();
        size(&self.input)
            + size(&self.output)
            + replay
                .map(|b| b.item.len() + b.content.len())
                .sum::<usize>()
    }

    /// Sealed content that cannot be left out without changing the
    /// conversation. An output compaction only repeats earlier turns.
    fn tied(&self) -> bool {
        let mut input = self.input.iter();
        input.any(|item| sealed(item) && !is_reasoning(item))
            || self.output.iter().any(|item| {
                sealed(item) && !matches!(kind(item).as_deref(), Some("reasoning" | "compaction"))
            })
    }

    fn into_output(self: Arc<Self>) -> Items {
        Arc::try_unwrap(self).map_or_else(|part| part.output.clone(), |part| part.output)
    }
}

/// Everything before a request, from the oldest.
#[derive(Clone)]
struct History {
    /// The response before these turns, if an upstream has to resolve it.
    base: Option<String>,
    ancestors: Vec<String>,
    turns: Vec<Past>,
    /// Only this connection has some of them.
    unsaved: bool,
    expires_at_ms: i64,
    /// Turns whose issuer has to continue them.
    tied: OnceLock<Vec<usize>>,
}

#[derive(Clone)]
struct Past {
    part: Arc<Part>,
    /// The turn with the issuer that verified this one. Unsent input was
    /// first sent together with the turn that follows it.
    issued: Option<usize>,
}

fn verified(parts: impl IntoIterator<Item = Arc<Part>>) -> Vec<Past> {
    let past = |part| Past { part, issued: None };
    let mut turns: Vec<_> = parts.into_iter().map(past).collect();
    let mut next = None;
    for (index, turn) in turns.iter_mut().enumerate().rev() {
        if turn.part.issuer.is_some() {
            next = Some(index);
        }
        turn.issued = next;
    }
    turns
}

impl History {
    fn after(base: Option<String>, expires_at_ms: i64) -> Self {
        Self {
            base,
            ancestors: Vec::new(),
            turns: Vec::new(),
            unsaved: false,
            expires_at_ms,
            tied: OnceLock::new(),
        }
    }

    /// None if nothing was sent yet.
    fn issuer(&self, turn: &Past) -> Option<&Issuer> {
        self.turns[turn.issued?].part.issuer.as_ref()
    }

    fn accepts(&self, target: &Target, operation: Operation) -> bool {
        let tied = self.tied.get_or_init(|| {
            let turns = self.turns.iter().filter(|turn| turn.part.tied());
            let mut tied: Vec<_> = turns.filter_map(|turn| turn.issued).collect();
            tied.dedup();
            tied
        });
        let mut issuers = tied
            .iter()
            .filter_map(|&at| self.turns[at].part.issuer.as_ref());
        issuers.all(|issuer| issuer.matches(target, operation))
    }

    /// A native upstream rejects reasoning that it cannot verify, whether an
    /// upstream returned it or the client sent it along.
    fn items(&self, target: &Target, native: bool) -> Items {
        let mut items = Vec::new();
        for turn in &self.turns {
            let issuer = self.issuer(turn);
            let own = issuer.is_none_or(|issuer| issuer.matches(target, target.operation));
            let input = turn.part.input.iter();
            items.extend(
                input
                    .filter(|item| !native || own || !(sealed(item) && is_reasoning(item)))
                    .cloned(),
            );
            let output = turn.part.output.iter();
            items.extend(output.filter(|item| !native || usable(item, own)).cloned());
        }
        items
    }

    fn replay(&self, target: &Target) -> Replay {
        let parts = self.turns.iter().map(|turn| &turn.part);
        Replay::new(
            parts
                .filter(|part| {
                    part.issuer
                        .as_ref()
                        .is_some_and(|issuer| issuer.matches(target, target.operation))
                })
                .flat_map(|part| part.replay.iter().cloned()),
        )
    }
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    encrypted_content: Option<serde::de::IgnoredAny>,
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

/// Whether only its issuer can read some part of the item.
fn sealed(item: &RawValue) -> bool {
    fn any(value: &Value) -> bool {
        match value {
            Value::Object(fields) => fields
                .iter()
                .any(|(name, v)| name == "encrypted_content" && !v.is_null() || any(v)),
            Value::Array(values) => values.iter().any(any),
            _ => false,
        }
    }
    // The name can be escaped as well, and only like this.
    let text = item.get();
    (text.contains("encrypted_content") || text.contains("\\u"))
        && serde_json::from_str(text).map_or(true, |item| any(&item))
}

fn kind(item: &RawValue) -> Option<String> {
    serde_json::from_str::<Head>(item.get()).ok()?.kind
}

fn is_reasoning(item: &RawValue) -> bool {
    kind(item).as_deref() == Some("reasoning")
}

/// The arguments of a truncated call are not complete.
fn whole(item: &RawValue) -> bool {
    serde_json::from_str::<Head>(item.get()).is_ok_and(|head| {
        let call = head.kind.is_some_and(|kind| kind.ends_with("_call"));
        !call || head.status.as_deref() != Some("incomplete")
    })
}

/// The continuation of one Responses request.
pub(super) struct Thread {
    archive: Archive,
    history: History,
    /// The request does not contain the history yet.
    expands: bool,
    store: bool,
    generates: bool,
    /// Items of an upstream that the input only names.
    references: Vec<String>,
    /// The turn also follows a conversation that only an upstream has.
    anchored: bool,
    slot: Slot,
}

impl Thread {
    /// Sealed content in the history restricts a native target to its issuer.
    /// A conversion decides itself what it can express.
    pub(super) fn accepts(&self, target: &Target, operation: Operation) -> bool {
        operation.dialect() != Dialect::OpenAiResponses || self.history.accepts(target, operation)
    }

    pub(super) fn verify(&self, planned: &Target, dispatched: &Target) -> Result<(), Error> {
        let native = planned.operation.dialect() == Dialect::OpenAiResponses;
        for turn in &self.history.turns {
            let part = &turn.part;
            if let Some(issuer) = self.history.issuer(turn)
                && issuer.matches(planned, planned.operation)
                && let Err(mismatch) = issuer.verify(dispatched)
                && (!part.replay.is_empty()
                    || native && part.input.iter().chain(&part.output).any(|i| sealed(i)))
            {
                return Err(mismatch);
            }
        }
        Ok(())
    }

    pub fn saved_items(&self) -> impl Iterator<Item = &RawValue> {
        let parts = self.history.turns.iter().map(|turn| &turn.part);
        parts
            .flat_map(|part| part.input.iter().chain(&part.output))
            .map(Box::as_ref)
    }

    /// Items in the history that only their upstream can resolve.
    pub fn references(&self) -> impl Iterator<Item = Resource> {
        let parts = self.history.turns.iter().map(|turn| &turn.part);
        parts
            .flat_map(|part| part.references.iter().cloned())
            .map(Resource::Item)
    }

    pub fn has_history(&self) -> bool {
        self.expands
    }

    /// `held` is what the request refers to besides the previous response.
    pub async fn open(
        archive: Archive,
        previous: Option<&str>,
        store: bool,
        generates: bool,
        held: &[Resource],
        slot: Slot,
    ) -> Result<Self, Error> {
        let (history, expands) = match slot.resume(&archive)? {
            Some(resumed) => resumed,
            None => {
                let loaded = match previous {
                    Some(id) => archive.load(id).await?,
                    None => None,
                };
                let expands = loaded.is_some();
                let new = || History::after(previous.map(str::to_owned), archive.expiry());
                (loaded.unwrap_or_else(new), expands)
            }
        };
        let references = held.iter().filter_map(|resource| match resource {
            Resource::Item(id) => Some(id.clone()),
            _ => None,
        });
        Ok(Self {
            archive,
            // A later turn may request storage, but that cannot grant permission
            // to persist an earlier connection-only input as part of its history.
            store: store && !history.unsaved,
            history,
            expands,
            generates,
            references: references.collect(),
            anchored: held.iter().any(|r| matches!(r, Resource::Conversation(_))),
            slot,
        })
    }

    /// The response that has to be resolved by its upstream.
    pub fn pinned(&self) -> Option<&str> {
        self.history.base.as_deref()
    }

    /// Whether the turn may outlive this connection.
    pub fn stored(&self) -> bool {
        self.store
    }

    /// Replace the reference to earlier turns with their items. A native
    /// request without one is left untouched.
    pub fn prepare(
        &self,
        request: &mut Request,
        target: &Target,
        native: bool,
    ) -> Result<Option<Replay>, Error> {
        let connected = self.archive.local.is_some();
        let keep = match self.store {
            true if !native => Some(Keep::Always),
            // An upstream continues its own responses, but not a cancelled one.
            true if connected => Some(Keep::Interrupted),
            false if connected => Some(Keep::Connection),
            _ => None,
        };
        let keep = keep.filter(|_| self.generates);
        self.slot.reset();
        if !self.expands && keep.is_none() {
            return Ok(None);
        }
        let Body::Complete(bytes) = &mut request.body else {
            return Err(invalid("body", "expected a complete JSON body"));
        };
        let mut fields: Fields =
            serde_json::from_slice(bytes).map_err(|_| invalid("body", "invalid JSON"))?;
        let input = input(fields.remove("input"))?;
        if self.expands {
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
            let mut items = self.history.items(target, native);
            items.extend(input.iter().cloned());
            match &self.history.base {
                Some(id) => fields.insert("previous_response_id".into(), raw(id)?),
                None => fields.remove("previous_response_id"),
            };
            fields.insert("input".into(), raw(&items)?);
            *bytes = serde_json::to_vec(&fields)
                .map_err(|_| Error::Unavailable)?
                .into();
            if bytes.len() > self.archive.records.limit {
                return Err(Error::Limit);
            }
            request.headers.remove(CONTENT_LENGTH);
        }
        let replay = self.history.replay(target);
        if let Some(keep) = keep {
            let call = Running {
                issuer: Some(Issuer::of(target)),
                native,
                references: self.references.clone(),
                replay: replay.clone(),
                ..Running::new(input)
            };
            self.slot.send(call, || self.draft(keep));
        }
        Ok(Some(if keep.is_some() {
            replay
        } else {
            replay.unsaved()
        }))
    }

    /// Keep the input of a request that asks for no generation.
    pub async fn warm(&self, body: &Bytes, id: &str, response: &[u8]) -> Result<(), Error> {
        let mut fields: Fields =
            serde_json::from_slice(body).map_err(|_| invalid("body", "invalid JSON"))?;
        let mut draft = self.draft(if self.store {
            Keep::Always
        } else {
            Keep::Connection
        });
        draft.late = input(fields.remove("input"))?;
        draft.known = Some(Known {
            id: id.to_owned(),
            response: Fields::new(),
            claim: None,
        });
        draft.save(Some(response)).await
    }

    fn draft(&self, keep: Keep) -> Draft {
        Draft {
            archive: self.archive.clone(),
            keep,
            past: self.history.clone(),
            anchored: self.anchored,
            shown: Vec::new(),
            parts: Vec::new(),
            held: None,
            call: None,
            late: Vec::new(),
            known: None,
            conversation: false,
            continued: false,
            broken: false,
        }
    }

    /// Commit a finished turn before the client learns that it has finished. A
    /// failed turn leaves nothing behind. One that the client left keeps its
    /// finished items. A connection does all of this itself.
    pub async fn watch(&self, target: &Target, mut response: Response) -> Result<Response, Error> {
        match &mut *self.slot.lock() {
            Some(draft) => {
                if let Some(issuer) = draft.call.as_mut().and_then(|c| c.issuer.as_mut()) {
                    issuer.dispatched(target);
                }
            }
            None => return Ok(response),
        }
        if self.archive.local.is_some() {
            return Ok(response);
        }
        let limit = self.archive.records.limit;
        if upstream::format(&response.headers) != Format::Sse {
            super::exchange::collect(&mut response, limit).await?;
            if let Body::Complete(bytes) = &response.body {
                self.slot.finish(bytes).await?;
            }
            return Ok(response);
        }
        let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
        let watch = Watch {
            records: Records::new(body, limit),
            slot: self.slot.clone(),
        };
        response.headers.remove(CONTENT_LENGTH);
        response.body = Body::Stream(Box::pin(futures_util::stream::try_unfold(
            watch,
            |mut watch| async move { Ok(watch.next().await?.map(|record| (record, watch))) },
        )));
        Ok(response)
    }
}

struct Watch {
    records: Records,
    slot: Slot,
}

impl Watch {
    async fn next(&mut self) -> Result<Option<Bytes>, StreamError> {
        if self.slot.lock().is_none() {
            return self.records.chunk().await;
        }
        match self.records.next(Framing::Sse).await {
            Ok(Some(record)) => self.observe(record).await.map(Some),
            ended => {
                self.slot.take();
                ended
            }
        }
    }

    async fn observe(&mut self, record: Bytes) -> Result<Bytes, StreamError> {
        let Some(event) = Event::parse(&record) else {
            return Ok(record);
        };
        match event_type(&event).as_deref() {
            Some("response.created") => {
                if let Some((id, response)) = created(&event) {
                    let begun = self.slot.begin(id, response).await;
                    begun.map_err(|e| StreamError::Processing(Box::new(e)))?;
                }
            }
            Some("response.output_item.done") => {
                #[derive(Deserialize)]
                struct Done<'a> {
                    output_index: u64,
                    #[serde(borrow)]
                    item: &'a RawValue,
                }
                let done = serde_json::from_slice::<Done>(&event.data).ok();
                self.slot
                    .add(done.map(|done| (done.output_index, done.item)));
            }
            Some("response.failed" | "error") => drop(self.slot.take()),
            Some("response.completed" | "response.incomplete") => {
                return self.finish(record, &event).await;
            }
            _ => {}
        }
        Ok(record)
    }

    async fn finish(&mut self, record: Bytes, event: &Event) -> Result<Bytes, StreamError> {
        let terminal: Terminal = serde_json::from_slice(&event.data).map_err(processing)?;
        if let Err(error) = self.slot.finish(terminal.response.get().as_bytes()).await {
            tracing::error!(%error, "response not stored");
            let mut event: Value = serde_json::from_slice(&event.data).map_err(processing)?;
            fail(&mut event);
            return Ok(format!("event: response.failed\ndata: {event}\n\n").into());
        }
        Ok(record)
    }
}

fn processing(error: serde_json::Error) -> StreamError {
    StreamError::Processing(Box::new(error))
}

#[derive(Deserialize)]
struct Terminal<'a> {
    #[serde(borrow)]
    response: &'a RawValue,
}

fn created(event: &Event) -> Option<(String, Fields)> {
    #[derive(Deserialize)]
    struct Created {
        response: Fields,
    }
    let Created { response } = serde_json::from_slice(&event.data).ok()?;
    let id = serde_json::from_str(response.get("id")?.get()).ok()?;
    Some((id, response))
}

/// The caller could not continue from an ID that is reported as completed.
pub(super) fn fail(event: &mut Value) {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    Always,
    /// Only what the upstream cannot continue by the ID that the client has.
    Interrupted,
    /// The caller asked not to store it.
    Connection,
}

/// A response that is not over, for all of its upstream calls. Without an
/// owner it was left by its client, and is kept as far as it got.
#[derive(Clone, Default)]
pub(super) struct Slot(Arc<Current>);

#[derive(Default)]
struct Current(Mutex<Option<Draft>>);

struct Draft {
    archive: Archive,
    keep: Keep,
    /// What came before the response.
    past: History,
    anchored: bool,
    /// Output that a later call already had in its input.
    shown: Items,
    /// The calls that are over.
    parts: Vec<Arc<Part>>,
    /// The upstream's response that has all of the first parts.
    held: Option<(String, usize)>,
    call: Option<Running>,
    /// Accepted input that no call has carried yet.
    late: Items,
    known: Option<Known>,
    /// Every call takes its history from a conversation, not from here.
    conversation: bool,
    /// More than one call was made.
    continued: bool,
    /// Some output was too long to be kept.
    broken: bool,
}

/// What the client was told.
struct Known {
    id: String,
    response: Fields,
    /// Only for the ID of an upstream that stores the response.
    claim: Option<Claim>,
}

struct Running {
    /// None until a target is known.
    issuer: Option<Issuer>,
    native: bool,
    input: Items,
    references: Vec<String>,
    replay: Replay,
    /// What its upstream calls it.
    id: Option<String>,
    /// The upstream did not say that it stores nothing.
    stored: bool,
    done: BTreeMap<u64, Box<RawValue>>,
    bytes: usize,
    broken: bool,
}

impl Running {
    fn new(input: Items) -> Self {
        Self {
            issuer: None,
            native: false,
            input,
            references: Vec::new(),
            replay: Replay::default(),
            id: None,
            stored: true,
            done: BTreeMap::new(),
            bytes: 0,
            broken: false,
        }
    }
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Option<Draft>> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self) -> Option<Draft> {
        self.lock().take()
    }

    fn with<T>(&self, change: impl FnOnce(&mut Draft) -> T) -> Option<T> {
        self.lock().as_mut().map(change)
    }

    /// Forget a target that did not answer.
    fn reset(&self) {
        self.lock().take_if(|draft| draft.known.is_none());
    }

    fn send(&self, call: Running, new: impl FnOnce() -> Draft) {
        let mut slot = self.lock();
        let draft = slot.get_or_insert_with(new);
        if draft.continued && draft.conversation && !draft.anchored {
            // The gateway put the earlier calls into the input of this one.
            draft.past = History::after(None, draft.past.expires_at_ms);
            draft.held = None;
            for part in draft.parts.drain(..) {
                draft.shown.extend(part.into_output());
            }
        }
        draft.call = Some(call);
    }

    /// The history of another call, and whether its request needs it.
    fn resume(&self, archive: &Archive) -> Result<Option<(History, bool)>, Error> {
        let slot = self.lock();
        let Some(draft) = &*slot else {
            return Ok(None);
        };
        if draft.archive.records.owner != archive.records.owner {
            return Err(Error::State(StateError::Missing));
        }
        Ok(Some(if draft.conversation {
            (History::after(None, draft.past.expires_at_ms), false)
        } else {
            (draft.history(), true)
        }))
    }

    /// The upstream has created a response. The client only gets to know the
    /// first ID.
    pub async fn begin(&self, id: String, response: Fields) -> Result<(), Error> {
        let first = self.with(|draft| {
            if let Some(call) = &mut draft.call {
                call.id = Some(id.clone());
                call.stored = response.get("store").is_none_or(|v| v.get() != "false");
            }
            let first = draft.known.is_none();
            first.then(|| (draft.archive.clone(), draft.keep))
        });
        let Some((archive, keep)) = first.flatten() else {
            return Ok(());
        };
        // The ID must not lead to an older turn.
        if let Some(local) = &archive.local {
            local.forget(&id);
        }
        let claim = match keep {
            Keep::Interrupted => Some(archive.claim(&id).await?),
            _ => None,
        };
        let known = Known {
            id,
            response,
            claim,
        };
        self.with(|draft| draft.known = Some(known));
        Ok(())
    }

    /// Add finished output. None if it could not be read.
    pub fn add(&self, item: Option<(u64, &RawValue)>) {
        self.with(|draft| {
            let Some(call) = &mut draft.call else { return };
            match item {
                Some((index, item))
                    if call.bytes + item.get().len() <= draft.archive.records.limit =>
                {
                    call.bytes += item.get().len();
                    call.done.insert(index, item.to_owned());
                }
                // A gap would change the conversation without notice.
                _ => call.broken = true,
            }
        });
    }

    /// Take input for the next call.
    pub fn accept(&self, items: Items) {
        self.with(|draft| draft.late.extend(items));
    }

    pub fn has_input(&self) -> bool {
        self.with(|draft| !draft.late.is_empty()) == Some(true)
    }

    /// Whether the last call went out in the client's own protocol.
    pub fn is_native(&self) -> bool {
        self.with(|draft| draft.call.as_ref().is_none_or(|call| call.native)) == Some(true)
    }

    /// The upstream has completed the running call. Its last event can repeat
    /// the whole output.
    pub fn end(&self, output: Items) {
        self.with(|draft| {
            let Some(call) = draft.call.take() else {
                return;
            };
            let held = draft.keep == Keep::Interrupted && call.native && call.stored;
            let held = call.id.clone().filter(|_| held);
            draft.push(call, output);
            if let Some(id) = held {
                draft.held = Some((id, draft.parts.len()));
            }
        });
    }

    /// Start another call of the same response with the accepted input.
    pub fn next(&self, conversation: bool) -> Result<Items, Error> {
        let next = self.with(|draft| {
            let parts = draft.parts.iter().map(|part| part.bytes());
            let bytes = size(&draft.shown) + size(&draft.late) + parts.sum::<usize>();
            if draft.broken || bytes > draft.archive.records.limit {
                return Err(Error::Limit);
            }
            let input = std::mem::take(&mut draft.late);
            draft.conversation = conversation;
            draft.continued = true;
            draft.call = Some(Running::new(input.clone()));
            if let Some(known) = &mut draft.known {
                // Not known until this call has ended.
                known.response.insert("usage".into(), raw(&())?);
            }
            Ok(input)
        });
        next.unwrap_or(Err(Error::Unavailable))
    }

    /// What the client has to find if it leaves while nothing runs.
    pub fn describe(&self, response: &Value) -> Result<(), Error> {
        let bytes = response.to_string();
        let response = serde_json::from_str(&bytes).map_err(|_| Error::Unavailable)?;
        self.with(|draft| {
            if let Some(known) = &mut draft.known {
                known.response = response;
            }
        });
        Ok(())
    }

    /// All finished output of the response.
    pub fn output(&self) -> Items {
        let output = self.with(|draft| {
            let parts = draft.parts.iter().flat_map(|part| &part.output);
            let done = draft.call.iter().flat_map(|call| call.done.values());
            let earlier = draft.shown.iter().chain(parts);
            earlier.chain(done).cloned().collect()
        });
        output.unwrap_or_default()
    }

    /// What a conversation does not have: the output of a call that was cut
    /// off, if there is one, and the input that no call has carried.
    pub fn rest(&self) -> (Option<Items>, Items) {
        let rest = self.with(|draft| {
            let done = draft.call.as_ref();
            let done = done.map(|call| call.done.values().cloned().collect());
            (done, draft.late.clone())
        });
        rest.unwrap_or_default()
    }

    /// The response was a single call that is over. `response` is the state
    /// that its upstream reported.
    pub async fn finish(&self, response: &[u8]) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Finished {
            id: String,
            status: Option<String>,
            #[serde(default)]
            output: Items,
        }
        // Nothing to keep, so it is not even read.
        if self.with(|draft| draft.is_held()) != Some(false) {
            self.take();
            return Ok(());
        }
        let Finished { id, status, output } =
            serde_json::from_slice(response).map_err(unreadable)?;
        if !matches!(status.as_deref(), None | Some("completed" | "incomplete")) {
            self.take();
            return Ok(());
        }
        if self.with(|draft| draft.known.is_none()) == Some(true) {
            let fields = serde_json::from_slice(response).map_err(unreadable)?;
            self.begin(id, fields).await?;
        }
        self.end(output);
        self.save(response).await
    }

    /// Keep the response as the client is about to see it.
    pub async fn save(&self, response: &[u8]) -> Result<(), Error> {
        // Not in the condition, which would hold the lock while it waits.
        let draft = self.take();
        match draft {
            Some(draft) => draft.save(Some(response)).await,
            None => Ok(()),
        }
    }

    /// A failed response leaves nothing behind. The upstream only knows its
    /// first call by this ID, which must not pass for the whole response.
    pub async fn discard(&self) {
        let draft = self.take();
        if let Some(draft) = draft
            && draft.continued
            && let Some(claim) = draft.known.and_then(|known| known.claim)
            && let Err(error) = draft.archive.release(&claim).await
        {
            tracing::warn!(%error, "failed response not released");
        }
    }
}

fn unreadable(_: serde_json::Error) -> Error {
    crate::api::invalid_response("response", "not a Responses object")
}

impl Drop for Current {
    fn drop(&mut self) {
        let draft = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        let draft = draft.take_if(|draft| draft.known.is_some() && draft.keep != Keep::Connection);
        if let Some(draft) = draft
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                if let Err(error) = draft.save(None).await {
                    tracing::warn!(%error, "response of a disconnected client not stored");
                }
            });
        }
    }
}

impl Draft {
    /// The upstream continues its only call by the ID that the client has.
    fn is_held(&self) -> bool {
        self.keep == Keep::Interrupted
            && !self.continued
            && self.late.is_empty()
            && self
                .call
                .as_ref()
                .is_some_and(|call| call.native && call.stored && call.id.is_some())
    }

    fn history(&self) -> History {
        let past = &self.past;
        let (base, earlier, rest) = match &self.held {
            Some((id, count)) => (Some(id.clone()), [].iter(), &self.parts[*count..]),
            None => (past.base.clone(), past.turns.iter(), &self.parts[..]),
        };
        let earlier = earlier.map(|turn: &Past| turn.part.clone());
        History {
            turns: verified(earlier.chain(rest.iter().cloned())),
            unsaved: past.unsaved,
            ..History::after(base, past.expires_at_ms)
        }
    }

    fn push(&mut self, call: Running, output: Items) {
        let output = if output.is_empty() {
            self.broken |= call.broken;
            call.done.into_values().collect()
        } else {
            output
        };
        self.parts.push(Arc::new(Part {
            // Without an answer, nobody has verified the input.
            issuer: call.issuer.filter(|_| call.id.is_some()),
            input: call.input,
            references: call.references,
            output: output.into_iter().filter(|item| whole(item)).collect(),
            replay: call.replay.take(),
        }));
    }

    /// `response` is None if the client left.
    async fn save(mut self, response: Option<&[u8]>) -> Result<(), Error> {
        if let Some(call) = self.call.take() {
            self.push(call, Items::new());
        }
        if !self.late.is_empty() {
            let late = std::mem::take(&mut self.late);
            self.push(Running::new(late), Items::new());
        }
        let Some(known) = self.known else {
            return Ok(());
        };
        let held = match self.held {
            // The upstream goes on from its own response.
            Some((id, count)) if id == known.id && count == self.parts.len() => return Ok(()),
            // The ID will lead here, so nothing can build on it over there.
            Some((id, _)) if id == known.id => None,
            held => held,
        };
        if self.anchored && held.is_none() {
            // Only the conversation goes on from here.
            return match &known.claim {
                Some(claim) if self.continued => self.archive.release(claim).await,
                _ => Ok(()),
            };
        }
        if self.broken {
            return Err(Error::Limit);
        }
        if let Some((id, count)) = held {
            self.past = History::after(Some(id), self.past.expires_at_ms);
            for part in self.parts.drain(..count) {
                self.shown.extend(part.into_output());
            }
        }
        let mut record = Record {
            ancestors: self.past.ancestors,
            base: self.past.base,
            shown: self.shown,
            parts: self.parts,
            response: None,
            expires_at_ms: self.past.expires_at_ms,
        };
        if record.bytes() > self.archive.records.limit {
            return Err(Error::Limit);
        }
        if self.keep == Keep::Connection {
            if let Some(local) = &self.archive.local {
                local.put(known.id, record);
            }
            return Ok(());
        }
        let mut fields = match response {
            Some(response) => serde_json::from_slice(response).map_err(unreadable)?,
            None => {
                let mut fields = known.response;
                fields.insert("status".into(), raw(&"incomplete")?);
                let details = json!({ "reason": "interrupted" });
                fields.insert("incomplete_details".into(), raw(&details)?);
                fields
            }
        };
        fields.remove("output");
        record.response = Some(fields);
        // A client that leaves now has already received the output.
        let archive = self.archive;
        let saved =
            tokio::spawn(async move { archive.write(&known.id, &record, known.claim).await });
        saved.await.map_err(|_| Error::Unavailable)?
    }
}

pub(super) fn input(field: Option<Box<RawValue>>) -> Result<Items, Error> {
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
