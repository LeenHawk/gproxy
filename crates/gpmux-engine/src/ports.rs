use crate::{Outcome, Snapshot};
use bytes::Bytes;
use gpmux_channel::BoxFuture;
use gpmux_protocol::{Dialect, OperationKey, Usage};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("storage: {0}")]
pub struct StoreError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

pub type StoreResult<'a, T> = BoxFuture<'a, Result<T, StoreError>>;

pub trait ConfigSource: Send + Sync {
    fn revision(&self) -> StoreResult<'_, i64>;
    fn load(&self) -> StoreResult<'_, Snapshot>;
}

pub trait CredentialStore: Send + Sync {
    fn get<'a>(&'a self, id: &'a str) -> StoreResult<'a, Option<StoredCredential>>;
    fn lease<'a>(&'a self, id: &'a str, ttl: Duration) -> StoreResult<'a, bool>;
    fn release<'a>(&'a self, id: &'a str) -> StoreResult<'a, ()>;
    fn replace<'a>(
        &'a self,
        id: &'a str,
        version: i64,
        secret: Value,
        expires_at_ms: Option<i64>,
    ) -> StoreResult<'a, bool>;
    fn disable<'a>(&'a self, id: &'a str, version: i64, reason: &'a str) -> StoreResult<'a, ()>;
}

pub struct StoredCredential {
    pub version: i64,
    pub secret: Value,
    pub expires_at_ms: Option<i64>,
}

pub trait Ledger: Send + Sync {
    fn record(&self, record: UsageRecord) -> StoreResult<'_, ()>;
}

#[derive(Debug, Clone)]
pub struct UsageRecord {
    pub call_id: String,
    pub caller: String,
    pub key: OperationKey,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub credential: Option<String>,
    pub upstream_model: Option<String>,
    pub usage: Option<Usage>,
    pub outcome: Outcome,
    pub attempts: u32,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
}

pub trait HistoryStore: Send + Sync {
    fn get<'a>(&'a self, caller: &'a str, id: &'a str) -> StoreResult<'a, Option<Turn>>;
    fn put<'a>(&'a self, caller: &'a str, id: &'a str, turn: Turn) -> StoreResult<'a, ()>;
}

#[derive(Debug, Clone)]
pub struct Turn {
    pub previous: Option<String>,
    pub dialect: Dialect,
    pub input: Bytes,
    pub output: Bytes,
    pub expires_at_ms: i64,
}
