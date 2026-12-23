//! Reconcile stale work with independent evidence. Never reissue a request.
use crate::store::{
    self, Store, UsageRecord,
    ledger::{Settlement, Unit},
};

pub enum Resolution {
    /// Still running upstream, for example an asynchronous video job.
    Pending,
    /// Positive evidence that the work never left the gateway.
    Unsent,
    /// Preserve reservations until an operator or provider can reconcile them.
    Unknown(String),
    Observed {
        settlement: Box<Settlement>,
        usage: Option<Box<UsageRecord>>,
    },
}

/// Claim one batch across instances. Use a cutoff older than the execution
/// heartbeat (60 seconds) plus storage latency. The host knows how to obtain
/// provider evidence and load the original quote.
pub async fn reconcile(
    store: &Store,
    stale_before_ms: i64,
    limit: u64,
    mut resolve: impl AsyncFnMut(&Unit) -> store::Result<Resolution>,
) -> store::Result<usize> {
    let now = super::now_ms();
    let batch = store.unfinished(stale_before_ms, now, limit).await?;
    for unit in &batch {
        let result = resolve(unit).await?;
        let now = super::now_ms();
        match result {
            Resolution::Pending => continue,
            Resolution::Unknown(reason) => {
                store
                    .mark_unknown(unit.side, &unit.id, &reason, now)
                    .await?;
            }
            Resolution::Unsent => {
                if !store.release(unit.side, &unit.id, now).await? {
                    store
                        .mark_unknown(unit.side, &unit.id, "dispatch status disputed", now)
                        .await?;
                }
            }
            Resolution::Observed { settlement, usage } => {
                store
                    .settle(unit.side, &unit.id, &settlement, usage.as_deref(), now)
                    .await?;
            }
        }
    }
    Ok(batch.len())
}
