use super::LogStore;
use crate::Result;
use serde::{Deserialize, Serialize};

/// All thresholds are optional. Age is measured from completion in seconds.
#[derive(Default, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Retention {
    pub bodies_secs: Option<u64>,
    pub records_secs: Option<u64>,
    pub usage_secs: Option<u64>,
    pub max_body_bytes: Option<u64>,
    /// Only configure when the host enforces a maximum connection lifetime.
    /// This must exceed that lifetime and the longest possible writer delay.
    pub abandoned_after_secs: Option<u64>,
}

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct Pruned {
    pub records: u64,
    pub audit: u64,
    pub segments: u64,
    pub usage: u64,
    pub blobs: u64,
    pub objects: u64,
}

impl LogStore {
    /// Run one pass. Expiring a log has no effect on the lifetime of usage.
    pub async fn maintain(&self, policy: Retention, now_ms: i64) -> Result<Pruned> {
        let cutoff = |seconds: u64| {
            now_ms.saturating_sub(i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX))
        };
        let mut result = Pruned::default();
        if let Some(ttl) = policy.abandoned_after_secs {
            result.records = self.prune_abandoned(cutoff(ttl)).await?;
        }
        if let Some(ttl) = policy.usage_secs {
            result.usage = self.store.prune_ledger(cutoff(ttl)).await?;
        }
        if let Some(ttl) = policy.records_secs {
            result.records += self.prune_records(cutoff(ttl)).await?;
            result.audit = self.store.prune_audit_events(cutoff(ttl)).await?;
        }
        if let Some(ttl) = policy.bodies_secs {
            result.segments = self.prune_bodies(cutoff(ttl)).await?;
        }
        result.blobs = self.collect_blobs(now_ms).await?;
        if let Some(bytes) = policy.max_body_bytes {
            result.segments += self.trim_to_bytes(bytes, now_ms).await?;
        }
        result.objects = self.delete_objects(now_ms).await?;
        Ok(result)
    }
}
