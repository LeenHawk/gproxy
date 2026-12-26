//! The tasks that keep a lease alive and post the cost of a dispatch.
use crate::{
    Error,
    engine::{
        access::attribution,
        accounting::{Accounting, CostEvidence, Observation},
        capture::now_ms,
        limits::Admission,
    },
    metering::{Completeness, RequestFacts, Usage},
    observability::{self, Timing},
    store::{
        Store, UsageRecord,
        ledger::{self, Outcome},
    },
};
use std::{
    collections::BTreeMap,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{
        mpsc,
        oneshot::{self, error::TryRecvError},
    },
    time::{Instant, sleep},
};

/// How often long work is marked alive. Recovery must wait longer than this.
const TOUCH: Duration = Duration::from_secs(60);

pub(super) struct End {
    pub outcome: Outcome,
    pub cost: CostEvidence,
    pub headers_at_ms: Option<i64>,
    pub metered: bool,
}

impl End {
    pub fn new(outcome: Outcome, cost: CostEvidence) -> Self {
        Self {
            outcome,
            cost,
            headers_at_ms: None,
            metered: false,
        }
    }
}

pub(super) struct Attempt {
    pub exchanges: Option<crate::engine::vendor::Exchanges>,
    pub store: Store,
    pub accounting: Arc<Accounting>,
    pub attempt: ledger::Attempt,
    pub permit: Admission,
    pub ordinal: u32,
    pub sent_at_ms: i64,
    pub _running: Option<mpsc::Sender<()>>,
}

impl Attempt {
    pub async fn run(
        self,
        end: oneshot::Receiver<End>,
        mut usage: oneshot::Receiver<Usage>,
    ) -> Result<(), Error> {
        let Self {
            store,
            accounting,
            attempt,
            permit,
            ..
        } = self;
        if let Err(error) = store.mark_sent(&attempt.id, now_ms()).await {
            tracing::warn!(?error, attempt = attempt.id, "cannot mark dispatch as sent");
        }
        let lost = AtomicBool::new(false);
        let wait = async {
            match end.await {
                Ok(end) => {
                    let usage = usage.try_recv();
                    (end, usage)
                }
                // The handle is gone, but its body may still be read.
                Err(_) => (
                    End::new(Outcome::Cancelled, CostEvidence::Metered),
                    usage.await.map_err(|_| TryRecvError::Closed),
                ),
            }
        };
        let (end, usage) = keep(Some(&store), &attempt.id, &permit, &lost, wait).await;
        let usage = usage.unwrap_or_else(|error| {
            // The observer was discarded unused: nothing to measure here.
            let unmetered = end.metered
                && end.outcome == Outcome::Succeeded
                && matches!(error, TryRecvError::Closed);
            unmeasured(if unmetered {
                Completeness::Complete
            } else {
                Completeness::Missing
            })
        });
        let now = now_ms();
        let mut record = UsageRecord {
            exchanges: self.exchanges.map(|trace| trace.take()).unwrap_or_default(),
            id: attempt.id.clone(),
            upstream_id: attempt.id.clone(),
            downstream_ids: attempt.call_id.iter().cloned().collect(),
            identity: attempt
                .identity
                .as_ref()
                .map(attribution)
                .unwrap_or_default(),
            provider: attempt.provider.clone(),
            credential_id: attempt.credential_id.clone(),
            operation: attempt.operation.clone(),
            model: attempt.model.clone(),
            attempt: Some(observability::Attempt {
                id: attempt.id.clone(),
                ordinal: self.ordinal,
            }),
            started_at_ms: attempt.dispatched_at_ms,
            ended_at_ms: now,
            timing: Timing {
                sent_at_ms: Some(self.sent_at_ms),
                headers_at_ms: end.headers_at_ms,
                ..Timing::default()
            },
            unit: None,
            usage,
        };
        if attempt.operation == "retrieve_video"
            && let Err(error) =
                super::video::poll(&store, &accounting, &attempt, &mut record, now).await
        {
            tracing::error!(%error, attempt=attempt.id,"video completion needs reconciliation");
        }
        let queued = end.outcome == Outcome::Succeeded
            && super::video::queued(&attempt.operation, &record.usage);
        let result = if queued {
            store
                .save_usage(&record)
                .await
                .map(drop)
                .map_err(Into::into)
        } else {
            accounting
                .settle(
                    &store,
                    &attempt,
                    Observation {
                        record: &record,
                        version: 1,
                        outcome: observed(end.outcome, &record.usage),
                        cost: end.cost,
                    },
                    now,
                )
                .await
        };
        if let Err(error) = &result {
            tracing::error!(?error, attempt = attempt.id, "cost settlement failed");
        }
        release(permit, &attempt.id).await;
        result.map_err(Error::Accounting)
    }
}

/// Keeps the caller's lease while any dispatch of the call is running.
pub(super) struct Caller {
    pub id: String,
    pub permit: Admission,
    pub lost: Arc<AtomicBool>,
}

impl Caller {
    pub async fn run(self, mut done: mpsc::Receiver<()>) -> Result<(), Error> {
        keep(None, &self.id, &self.permit, &self.lost, done.recv()).await;
        release(self.permit, &self.id).await;
        Ok(())
    }
}

/// Renew the permits and mark the unit in the store alive until `work` is done. A failed
/// renewal is tried again, an expired permit cannot be recovered.
async fn keep<T>(
    store: Option<&Store>,
    id: &str,
    permit: &Admission,
    lost: &AtomicBool,
    work: impl Future<Output = T>,
) -> T {
    let mut work = pin!(work);
    let mut renewal = permit.renewal_interval();
    let mut touched = Instant::now();
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done,
            _ = sleep(renewal.map_or(TOUCH, |every| every.min(TOUCH))) => {}
        }
        if renewal.is_some() {
            match permit.renew().await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(id, "concurrency permit expired");
                    lost.store(true, Ordering::Relaxed);
                    renewal = None;
                }
                Err(error) => tracing::warn!(%error, id, "cannot renew concurrency permit"),
            }
        }
        if let Some(store) = store
            && touched.elapsed() >= TOUCH
        {
            if let Err(error) = store.touch(id, now_ms()).await {
                tracing::warn!(?error, id, "cannot mark ledger unit as alive");
            }
            touched = Instant::now();
        }
    }
}

/// A permit that cannot be released expires by itself.
async fn release(permit: Admission, id: &str) {
    if let Err(error) = permit.finish().await {
        tracing::warn!(%error, id, "cannot release concurrency permit");
    }
}

/// A response can end cleanly although the generation in it broke off.
fn observed(outcome: Outcome, usage: &Usage) -> Outcome {
    match (outcome, usage.completeness) {
        (Outcome::Succeeded, Completeness::Partial) => Outcome::Partial,
        _ => outcome,
    }
}

pub(super) fn unmeasured(completeness: Completeness) -> Usage {
    Usage {
        request: RequestFacts::default(),
        response_model: None,
        actual_service_tier: None,
        actual_size: None,
        actual_quality: None,
        video_job_id: None,
        quantities: BTreeMap::new(),
        reported: BTreeMap::new(),
        completeness,
    }
}
