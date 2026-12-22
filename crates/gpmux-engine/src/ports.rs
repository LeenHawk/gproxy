//! What the engine needs from storage. Object safe, so the engine is not
//! generic over a database connection.

use crate::{Outcome, Snapshot};
use gpmux_channel::BoxFuture;
use gpmux_protocol::{OperationKey, Usage};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("storage: {0}")]
pub struct StoreError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

pub type StoreResult<'a, T> = BoxFuture<'a, Result<T, StoreError>>;

pub trait ConfigSource: Send + Sync {
    /// Cheap; polled to notice changes made elsewhere.
    fn revision(&self) -> StoreResult<'_, i64>;
    /// Everything, read at a single revision.
    fn load(&self) -> StoreResult<'_, Snapshot>;
}

/// Renewal is `lease`, `get`, renew upstream, `replace`, and only then use.
/// The lease avoids duplicate renewals; `replace` is what makes them safe.
pub trait CredentialStore: Send + Sync {
    fn get<'a>(&'a self, id: &'a str) -> StoreResult<'a, Option<StoredCredential>>;
    /// `false`: someone else is renewing it. Expires by itself after `ttl`.
    fn lease<'a>(&'a self, id: &'a str, ttl: Duration) -> StoreResult<'a, bool>;
    fn release<'a>(&'a self, id: &'a str) -> StoreResult<'a, ()>;
    /// `false`: `version` is no longer current and nothing was written.
    fn replace<'a>(
        &'a self,
        id: &'a str,
        version: i64,
        secret: Value,
        expires_at_ms: Option<i64>,
    ) -> StoreResult<'a, bool>;
    fn disable<'a>(&'a self, id: &'a str, version: i64, reason: &'a str) -> StoreResult<'a, ()>;
}

/// Decrypted. No `Debug`.
pub struct StoredCredential {
    pub version: i64,
    pub secret: Value,
    pub expires_at_ms: Option<i64>,
}

pub trait Ledger: Send + Sync {
    /// Idempotent by `call_id`.
    fn record(&self, record: UsageRecord) -> StoreResult<'_, ()>;
}

#[derive(Debug, Clone)]
pub struct UsageRecord {
    pub call_id: String,
    pub caller: String,
    pub key: OperationKey,
    pub model: Option<String>,
    /// `None` when no attempt was made.
    pub provider: Option<String>,
    pub credential: Option<String>,
    pub upstream_model: Option<String>,
    pub usage: Option<Usage>,
    pub outcome: Outcome,
    pub attempts: u32,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
}
