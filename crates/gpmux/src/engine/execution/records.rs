//! Caller-owned documents. A versioned head publishes one immutable set of
//! parts at a time. Writers that lose a race cannot overwrite a newer turn.
use super::{Runtime, new_id};
use crate::{
    Error,
    billing::Identity,
    cache::{Cache, CasOutcome, Replacement, Version},
    convert::state::StateError,
    engine::routing::{key, unavailable},
    transport::{Body, Response},
};
use http::{
    HeaderMap, StatusCode,
    header::{CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};

const CHUNK: usize = 512 * 1024;
#[derive(Clone)]
pub(super) struct Records {
    pub cache: Arc<dyn Cache>,
    pub owner: String,
    pub limit: usize,
    pub ttl: Duration,
}

#[derive(Clone, Debug)]
pub(super) struct Stamp {
    version: Version,
    parts: Option<Parts>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Parts {
    generation: String,
    bytes: usize,
}

impl Parts {
    fn keys(&self, head: &str) -> impl Iterator<Item = String> {
        (0..self.bytes.div_ceil(CHUNK)).map(move |i| format!("{head}/{}/{i}", self.generation))
    }
}

impl Records {
    pub fn new(rt: &Runtime, identity: &Identity) -> Self {
        Self {
            cache: rt.cache.clone(),
            owner: identity.namespace(),
            limit: rt.config.document_limit,
            ttl: rt.config.resource_ttl,
        }
    }
    fn head(&self, kind: &str, id: &str) -> String {
        if kind == "history" {
            key(&(kind, &self.owner, id))
        } else {
            key(&("document", &self.owner, kind, id))
        }
    }
    pub async fn get<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
    ) -> Result<Option<(T, Stamp)>, Error> {
        let head = self.head(kind, id);
        let Some(entry) = self.cache.get(&head).await.map_err(unavailable)? else {
            return Ok(None);
        };
        self.decode(&head, entry).await.map(Some)
    }

    pub async fn get_many<T: DeserializeOwned>(
        &self,
        kind: &str,
        ids: &[&str],
    ) -> Result<Vec<Option<T>>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<_> = ids.iter().map(|id| self.head(kind, id)).collect();
        let entries = self.cache.get_many(&keys).await.map_err(unavailable)?;
        let mut results = Vec::with_capacity(entries.len());
        for (head, entry) in keys.iter().zip(entries) {
            results.push(match entry {
                Some(entry) => Some(self.decode::<T>(head, entry).await?.0),
                None => None,
            });
        }
        Ok(results)
    }

    async fn decode<T: DeserializeOwned>(
        &self,
        head: &str,
        entry: crate::cache::Entry,
    ) -> Result<(T, Stamp), Error> {
        let mut stamp = Stamp {
            version: entry.version,
            parts: None,
        };
        // Existing Responses turns have a four-byte count and inline first part.
        // New large documents start with 0xff, which cannot occur in JSON.
        let bytes = if entry.value.first() == Some(&0) {
            let count: u32 = u32::from_be_bytes(
                entry
                    .value
                    .get(..4)
                    .and_then(|s| s.try_into().ok())
                    .ok_or(Error::Unavailable)?,
            );
            let mut bytes = entry.value;
            bytes.drain(..4);
            if count > 1 {
                let keys: Vec<_> = (1..count).map(|n| format!("{head}/{n}")).collect();
                for part in self.cache.get_many(&keys).await.map_err(unavailable)? {
                    bytes.extend(part.ok_or(Error::State(StateError::Expired))?.value);
                }
            }
            bytes
        } else if let Some(meta) = entry.value.strip_prefix(&[0xff]) {
            let parts: Parts = serde_json::from_slice(meta).map_err(|_| Error::Unavailable)?;
            if parts.bytes > self.limit.saturating_mul(3) {
                return Err(Error::Limit);
            }
            let keys: Vec<_> = parts.keys(head).collect();
            let mut bytes = Vec::with_capacity(parts.bytes);
            for chunk in self.cache.get_many(&keys).await.map_err(unavailable)? {
                bytes.extend(chunk.ok_or(Error::State(StateError::Expired))?.value);
            }
            if bytes.len() != parts.bytes {
                return Err(Error::Unavailable);
            }
            stamp.parts = Some(parts);
            bytes
        } else {
            entry.value
        };
        let value = serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)?;
        Ok((value, stamp))
    }

    pub async fn put<T: Serialize + Sync>(
        &self,
        kind: &str,
        id: &str,
        expected: Option<&Stamp>,
        value: &T,
    ) -> Result<Stamp, Error> {
        let head = self.head(kind, id);
        let mut value = serde_json::to_vec(value).map_err(|_| Error::Unavailable)?;
        if value.len() > self.limit.saturating_mul(3) {
            return Err(Error::Limit);
        }
        let mut parts = None;
        if value.len() > CHUNK {
            let meta = Parts {
                generation: new_id(),
                bytes: value.len(),
            };
            for (key, chunk) in meta.keys(&head).zip(value.chunks(CHUNK)) {
                self.cache
                    .put(&key, chunk.to_vec(), self.ttl)
                    .await
                    .map_err(unavailable)?;
            }
            value = vec![0xff];
            serde_json::to_writer(&mut value, &meta).map_err(|_| Error::Unavailable)?;
            parts = Some(meta);
        }
        let replace = Replacement {
            value,
            ttl: self.ttl,
        };
        match self
            .cache
            .compare_exchange(&head, expected.map(|s| s.version), Some(replace))
            .await
            .map_err(unavailable)?
        {
            CasOutcome::Applied(Some(version)) => {
                self.discard(&head, expected.and_then(|e| e.parts.as_ref()))
                    .await;
                Ok(Stamp { version, parts })
            }
            CasOutcome::Conflict => {
                self.discard(&head, parts.as_ref()).await;
                Err(Error::State(StateError::Conflict))
            }
            CasOutcome::Applied(None) => Err(Error::Unavailable),
        }
    }

    pub async fn remove(&self, kind: &str, id: &str, expected: &Stamp) -> Result<(), Error> {
        let head = self.head(kind, id);
        match self
            .cache
            .compare_exchange(&head, Some(expected.version), None)
            .await
            .map_err(unavailable)?
        {
            CasOutcome::Applied(_) => {
                self.discard(&head, expected.parts.as_ref()).await;
                Ok(())
            }
            CasOutcome::Conflict => Err(Error::State(StateError::Conflict)),
        }
    }
    async fn discard(&self, head: &str, parts: Option<&Parts>) {
        if let Some(parts) = parts {
            for key in parts.keys(head) {
                // The head is committed. Unreachable parts also expire by TTL.
                let _ = self.cache.delete(&key).await;
            }
        }
    }
}

pub(super) fn json(status: StatusCode, value: &impl Serialize) -> Result<Response, Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Unavailable)?;
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(Response {
        status,
        headers,
        body: Body::Complete(bytes.into()),
    })
}
