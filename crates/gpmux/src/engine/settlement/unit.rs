//! The tasks that keep a lease alive and post its ledger unit.
use crate::{
    Error,
    billing::pricing::{self, Charge, Evidence, Money, Share, Status},
    engine::{
        access::attribution,
        accounting::{Accounting, CostEvidence, Observation, UpstreamObservation},
        capture::now_ms,
        limits::Admission,
    },
    metering::{Completeness, RequestFacts, Usage},
    observability::{self, Timing},
    store::{
        Store, UsageRecord,
        ledger::{self, Outcome, Side},
    },
};
use serde::Deserialize;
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
    /// The caller received this usage.
    pub deliver: bool,
}

impl End {
    pub fn new(outcome: Outcome, cost: CostEvidence) -> Self {
        Self {
            outcome,
            cost,
            headers_at_ms: None,
            metered: false,
            deliver: false,
        }
    }
}

/// What a finished dispatch contributes to the sale.
pub(super) struct Settled {
    pub cost: Option<Resold>,
    pub usage: Option<Usage>,
}

pub(super) struct Resold {
    unit: String,
    kind: String,
    charge: Charge,
}

pub(super) struct Attempt {
    pub exchanges: Option<crate::engine::vendor::Exchanges>,
    pub store: Store,
    pub accounting: Arc<Accounting>,
    pub attempt: ledger::Attempt,
    pub permit: Admission,
    pub ordinal: u32,
    pub sent_at_ms: i64,
    pub resale: bool,
    pub settled: Option<mpsc::UnboundedSender<Settled>>,
}

impl Attempt {
    pub async fn run(
        self,
        end: oneshot::Receiver<End>,
        mut usage: oneshot::Receiver<Usage>,
    ) -> Result<Usage, Error> {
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
        let (end, usage) = keep(&store, Side::Cost, &attempt.id, &permit, &lost, wait).await;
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
        let cost = self.resale.then(|| {
            charge(
                &accounting,
                attempt.quote.as_ref(),
                &record.usage,
                &end.cost,
            )
        });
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
                .settle_attempt(
                    &store,
                    &attempt,
                    UpstreamObservation {
                        record: &record,
                        version: 1,
                        outcome: observed(end.outcome, &record.usage),
                        observation_id: &attempt.id,
                        cost: end.cost,
                    },
                    now,
                )
                .await
                .map(drop)
        };
        if let Err(error) = &result {
            tracing::error!(?error, attempt = attempt.id, "cost settlement failed");
        }
        release(permit, &attempt.id).await;
        if let Some(settled) = self.settled {
            let _ = settled.send(Settled {
                cost: cost.map(|charge| Resold {
                    unit: attempt.id,
                    kind: attempt.purpose,
                    charge,
                }),
                usage: end.deliver.then(|| record.usage.clone()),
            });
        }
        result.map(|_| record.usage).map_err(Error::Accounting)
    }
}

/// Costs are settled independently. A client buys one response containing
/// all candidates. Missing observations must never become measured zeros.
fn add_candidate(sum: &mut Usage, next: Usage) {
    if next.actual_service_tier != sum.actual_service_tier {
        sum.actual_service_tier = None;
    }
    if next.response_model != sum.response_model {
        sum.response_model = None;
    }
    if next.completeness != Completeness::Complete || sum.completeness != Completeness::Complete {
        sum.completeness = Completeness::Partial;
    }
    sum.quantities.retain(|metric, n| {
        if matches!(metric, crate::metering::Metric::Requests) {
            return true;
        }
        let Some(m) = next.quantities.get(metric) else {
            return false;
        };
        match n.checked_add(*m) {
            Some(total) => {
                *n = total;
                true
            }
            None => {
                sum.completeness = Completeness::Partial;
                false
            }
        }
    });
}

pub(super) struct Sale {
    pub store: Store,
    pub accounting: Arc<Accounting>,
    pub call: Arc<ledger::Call>,
    pub permit: Admission,
    pub lost: Arc<AtomicBool>,
}

impl Sale {
    pub async fn run(
        self,
        outcome: oneshot::Receiver<Outcome>,
        mut settled: mpsc::UnboundedReceiver<Settled>,
    ) -> Result<(), Error> {
        let Self {
            store,
            accounting,
            call,
            permit,
            lost,
        } = self;
        let mut costs = Vec::new();
        let mut usage = None;
        // Ends once the handle and every dispatch are done.
        let wait = async {
            while let Some(part) = settled.recv().await {
                costs.extend(part.cost);
                if let Some(measured) = part.usage {
                    match &mut usage {
                        None => usage = Some(measured),
                        Some(total) => add_candidate(total, measured),
                    }
                }
            }
            outcome.await.unwrap_or(Outcome::Cancelled)
        };
        let outcome = keep(&store, Side::Sale, &call.id, &permit, &lost, wait).await;
        let usage = usage.unwrap_or_else(|| unmeasured(Completeness::Missing));
        if outcome == Outcome::Succeeded && super::video::queued(&call.operation, &usage) {
            release(permit, &call.id).await;
            return Ok(());
        }
        let costs: Vec<_> = costs
            .iter()
            .map(|cost| pricing::Cost {
                unit: &cost.unit,
                kind: &cost.kind,
                charge: &cost.charge,
                share: Share::WHOLE,
            })
            .collect();
        let now = now_ms();
        let report = Observation {
            id: &call.id,
            version: 1,
            outcome: observed(outcome, &usage),
            finished_at_ms: now,
            evidence: Evidence {
                costs: &costs,
                ..Evidence::new(&usage)
            },
        };
        let result = accounting.settle_call(&store, &call, report, now).await;
        if let Err(error) = &result {
            tracing::error!(?error, call = call.id, "sale settlement failed");
        }
        release(permit, &call.id).await;
        result.map(drop).map_err(Error::Accounting)
    }
}

/// Renew the permits and mark the unit alive until `work` is done. A failed
/// renewal is tried again, an expired permit cannot be recovered.
async fn keep<T>(
    store: &Store,
    side: Side,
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
        if touched.elapsed() >= TOUCH {
            if let Err(error) = store.touch(side, &[id], now_ms()).await {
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

pub(super) fn bare(status: Status) -> Charge {
    Charge {
        status,
        amount: None,
        ..Charge::confirmed(
            Money {
                currency: String::new(),
                nanos: 0,
            },
            None,
        )
    }
}

/// The cost as a resale plan reads it. Anything unpriced stays unknown.
pub(super) fn charge(
    accounting: &Accounting,
    quote: Option<&ledger::Quote>,
    usage: &Usage,
    evidence: &CostEvidence,
) -> Charge {
    match evidence {
        CostEvidence::Unconsumed => bare(Status::Free),
        CostEvidence::Confirmed(money) => Charge::confirmed(money.clone(), None),
        CostEvidence::Metered => quote
            .and_then(|quote| pricing::Quote::deserialize(&quote.terms).ok())
            .and_then(|terms| accounting.prices.charge(&terms, &Evidence::new(usage)).ok())
            .unwrap_or_else(|| bare(Status::Unknown)),
    }
}
