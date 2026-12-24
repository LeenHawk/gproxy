//! The cached record of one upload and the parts it refers to. Every change of
//! the record is a compare-and-swap, so instances need no common lock.
use crate::{
    Error,
    cache::{Cache, CasOutcome, Replacement, Version},
    convert::state::StateError,
    engine::{
        Target,
        execution::{Runtime, new_id, now_ms},
        routing::{key, unavailable},
    },
    protocol::OperationKind,
    resource,
    transport::{Body, StreamError},
};
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use std::{mem::take, sync::Arc, time::Duration};

/// Half of the default value limit of a cache.
const PART: usize = 512 * 1024;
/// Uploads of one caller that may hold parts at the same time.
const STORED_UPLOADS: u32 = 16;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub provider: String,
    pub credential: String,
    pub dialect: String,
    pub path: String,
    pub query: Option<String>,
    pub file_name: Option<Vec<u8>>,
    pub boundary: String,
    /// Everything of the final body before the file content.
    pub head: String,
    pub size: Option<usize>,
    pub received: usize,
    pub parts: Vec<Part>,
    pub slot: Option<[u8; 32]>,
    pub expires_at_ms: i64,
    pub phase: Phase,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Part {
    id: String,
    size: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Phase {
    Active,
    /// Claimed by one finalize. Stays so if its result is unknown.
    Finalizing,
    Done {
        content_type: Option<String>,
        body: String,
    },
}

impl Record {
    pub fn tail(&self) -> String {
        format!("\r\n--{}--\r\n", self.boundary)
    }

    /// Bytes the file may still grow by.
    pub fn room(&self, document_limit: usize) -> usize {
        let limit = document_limit.saturating_sub(self.head.len() + self.tail().len());
        self.size
            .unwrap_or(limit)
            .min(limit)
            .saturating_sub(self.received)
    }

    pub fn ttl(&self) -> Result<Duration, Error> {
        u64::try_from(self.expires_at_ms - now_ms())
            .ok()
            .filter(|left| *left > 0)
            .map(Duration::from_millis)
            .ok_or(Error::Resource(resource::Error::Expired))
    }

    /// The target chosen at the start, if it is still configured.
    pub fn target(&self, rt: &Runtime) -> Result<Target, Error> {
        let endpoint = rt.provider(&self.provider).ok_or(Error::NoTarget)?;
        let operation = endpoint
            .operations(None)
            .iter()
            .copied()
            .find(|operation| {
                operation.kind() == OperationKind::UploadFile
                    && operation.dialect().as_str() == self.dialect
            })
            .ok_or(Error::NoTarget)?;
        Ok(Target {
            provider: self.provider.clone(),
            credential_id: self.credential.clone(),
            model: None,
            operation,
        })
    }
}

pub(super) struct Session {
    pub cache: Arc<dyn Cache>,
    pub owner: String,
    pub token: String,
    pub record: Record,
    pub version: Version,
}

/// The owner is part of the key: a foreign token looks like an unknown one.
fn session_key(owner: &str, token: &str) -> String {
    key(&("upload", owner, token))
}

fn part_key(token: &str, id: &str) -> String {
    key(&("upload_part", token, id))
}

pub(super) async fn create(
    cache: &dyn Cache,
    owner: &str,
    token: &str,
    record: &Record,
) -> Result<(), Error> {
    cache
        .put(&session_key(owner, token), encode(record)?, record.ttl()?)
        .await
        .map_err(unavailable)?;
    Ok(())
}

fn encode(record: &Record) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(record).map_err(|_| Error::State(StateError::Unavailable))
}

impl Session {
    pub async fn load(rt: &Runtime, owner: String, token: String) -> Result<Self, Error> {
        let cache = rt.cache.clone();
        let entry = cache
            .get(&session_key(&owner, &token))
            .await
            .map_err(unavailable)?
            .ok_or(Error::Resource(resource::Error::NotFound))?;
        let record = serde_json::from_slice(&entry.value)
            .map_err(|_| Error::State(StateError::Unavailable))?;
        Ok(Self {
            cache,
            owner,
            token,
            record,
            version: entry.version,
        })
    }

    /// Replace the record, or delete it. False if another request was faster.
    pub async fn replace(&mut self, record: Option<Record>) -> Result<bool, Error> {
        let replacement = match &record {
            Some(record) => Some(Replacement {
                value: encode(record)?,
                ttl: record.ttl()?,
            }),
            None => None,
        };
        let outcome = self
            .cache
            .compare_exchange(
                &session_key(&self.owner, &self.token),
                Some(self.version),
                replacement,
            )
            .await
            .map_err(unavailable)?;
        let CasOutcome::Applied(version) = outcome else {
            return Ok(false);
        };
        if let (Some(record), Some(version)) = (record, version) {
            self.record = record;
            self.version = version;
        }
        Ok(true)
    }

    fn slots(&self) -> String {
        key(&("upload_slots", &self.owner))
    }

    /// Everything the session stores beside its record.
    pub fn stash(&self) -> Stash {
        Stash {
            cache: self.cache.clone(),
            keys: self
                .record
                .parts
                .iter()
                .map(|part| part_key(&self.token, &part.id))
                .collect(),
            slot: self
                .record
                .slot
                .map(|slot| (self.slots(), Version::from_bytes(slot))),
        }
    }

    /// Store a chunk. It counts only once the record refers to all of it.
    pub async fn append(
        &mut self,
        body: Body,
        room: usize,
        granularity: usize,
    ) -> Result<(), Error> {
        let mut next = self.record.clone();
        let ttl = next.ttl()?;
        let mut stash = Stash {
            cache: self.cache.clone(),
            keys: Vec::new(),
            slot: None,
        };
        if next.slot.is_none() {
            let slots = self.slots();
            let slot = self
                .cache
                .acquire_permit(&slots, STORED_UPLOADS, ttl)
                .await
                .map_err(unavailable)?
                .ok_or(Error::Limit)?;
            next.slot = Some(*slot.as_bytes());
            stash.slot = Some((slots, slot));
        }
        let mut body = match body {
            Body::Complete(bytes) => stream::iter([Ok(bytes)]).boxed(),
            Body::Stream(stream) => stream,
        };
        let mut size = 0;
        let mut pending = Vec::new();
        while let Some(mut bytes) = body.try_next().await.map_err(interrupted)? {
            if bytes.len() > room - size {
                return Err(Error::Resource(resource::Error::TooLarge));
            }
            size += bytes.len();
            while !bytes.is_empty() {
                let count = bytes.len().min(PART - pending.len());
                pending.extend_from_slice(&bytes.split_to(count));
                if pending.len() == PART {
                    let part = stash.put(&self.token, take(&mut pending), ttl).await?;
                    next.parts.push(part);
                }
            }
        }
        if !pending.is_empty() {
            next.parts.push(stash.put(&self.token, pending, ttl).await?);
        }
        next.received += size;
        if !size.is_multiple_of(granularity) && next.size != Some(next.received) {
            return Err(Error::Resource(resource::Error::LengthMismatch));
        }
        match self.replace(Some(next)).await {
            Ok(true) => stash.keep(),
            Ok(false) => return Err(Error::State(StateError::Conflict)),
            // The record may refer to the parts already.
            Err(error) => {
                stash.keep();
                return Err(error);
            }
        }
        Ok(())
    }

    /// The final multipart body, with the last chunk that was never stored.
    pub async fn assemble(&self, last: &[u8]) -> Result<Bytes, Error> {
        let record = &self.record;
        let tail = record.tail();
        let size = record.head.len() + record.received + last.len() + tail.len();
        let mut body = Vec::with_capacity(size);
        body.extend_from_slice(record.head.as_bytes());
        for part in &record.parts {
            let entry = self
                .cache
                .get(&part_key(&self.token, &part.id))
                .await
                .map_err(unavailable)?
                .filter(|entry| entry.value.len() == part.size)
                // A full cache may drop values early.
                .ok_or(Error::Resource(resource::Error::Storage))?;
            body.extend_from_slice(&entry.value);
        }
        body.extend_from_slice(last);
        body.extend_from_slice(tail.as_bytes());
        Ok(body.into())
    }
}

/// Parts and the slot of an upload, removed on drop unless they are kept.
pub(super) struct Stash {
    cache: Arc<dyn Cache>,
    keys: Vec<String>,
    slot: Option<(String, Version)>,
}

impl Stash {
    async fn put(&mut self, token: &str, value: Vec<u8>, ttl: Duration) -> Result<Part, Error> {
        let id = new_id();
        let size = value.len();
        let key = part_key(token, &id);
        self.keys.push(key.clone());
        self.cache
            .put(&key, value, ttl)
            .await
            .map_err(unavailable)?;
        Ok(Part { id, size })
    }

    pub fn keep(mut self) {
        self.keys.clear();
        self.slot = None;
    }
}

impl Drop for Stash {
    fn drop(&mut self) {
        let (keys, slot) = (take(&mut self.keys), self.slot.take());
        if keys.is_empty() && slot.is_none() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let cache = self.cache.clone();
        runtime.spawn(async move {
            for key in keys {
                if let Err(error) = cache.delete(&key).await {
                    tracing::warn!(%error, "upload part left to expire");
                }
            }
            if let Some((key, slot)) = slot
                && let Err(error) = cache.release_permit(&key, slot).await
            {
                tracing::warn!(%error, "upload slot left to expire");
            }
        });
    }
}

fn interrupted(error: StreamError) -> Error {
    match error {
        StreamError::Client(reason) => Error::ClientTransport(reason),
        StreamError::Cancelled => Error::Cancelled,
        _ => Error::Limit,
    }
}
