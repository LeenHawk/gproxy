//! Settlement of one HTTP call and the upstream dispatches made for it.
//!
//! A [`Logical`] holds the caller's lease and the sale, a [`Physical`] one
//! upstream lease and its cost. Each is settled by its own task, which starts
//! with the lease and outlives the handle. Dropping a handle settles it as
//! cancelled, and a caller that stops waiting does not stop the settlement.
//! The sale is posted after the cost of every dispatch.
mod delivery;
mod recovery;
pub use recovery::{Resolution, reconcile};
mod unit;
pub(super) mod video;

use super::{
    Metering,
    accounting::{Accounting, Authorized, CostEvidence},
    capture::now_ms,
};
use crate::{
    Error,
    metering::Usage,
    store::{
        Store,
        ledger::{self, Outcome},
    },
    transport::Response,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{AbortHandle, JoinHandle},
};
use unit::{Attempt, End, Sale, Settled};

tokio::task_local! {
    /// Lets a caller that drops a response wait until its leases are back.
    /// Every task started in this scope subscribes while it settles.
    pub(super) static UNSETTLED: Arc<watch::Sender<()>>;
}

/// Run a settlement on its own, known to the scope that started it.
pub(super) fn settle<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> JoinHandle<T> {
    let Ok(scope) = UNSETTLED.try_with(Arc::clone) else {
        return tokio::spawn(work);
    };
    let unsettled = scope.subscribe();
    tokio::spawn(async move {
        let _unsettled = unsettled;
        UNSETTLED.scope(scope, work).await
    })
}

/// Run a call that goes on while its caller is busy with something else. A
/// call that is not polled would keep the store connection it has. Dropping
/// the returned future cancels the call.
pub(super) async fn dispatch<T: Send + 'static>(
    work: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    struct Cancel(AbortHandle);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let task = settle(work);
    let _cancel = Cancel(task.abort_handle());
    join(task).await
}

pub struct Logical {
    store: Store,
    accounting: Arc<Accounting>,
    attempts: u32,
    open: Option<Open>,
}

struct Open {
    call: Arc<ledger::Call>,
    lost: Arc<AtomicBool>,
    settled: mpsc::UnboundedSender<Settled>,
    finish: Option<Finish>,
}

struct Finish {
    report: oneshot::Sender<Outcome>,
    task: JoinHandle<Result<(), Error>>,
}

impl Logical {
    pub fn new(store: Store, accounting: Arc<Accounting>) -> Self {
        Self {
            store,
            accounting,
            attempts: 0,
            open: None,
        }
    }

    /// Pass to `Work::Continue` for every dispatch after the first.
    pub fn call(&self) -> Option<&ledger::Call> {
        self.open.as_ref().map(|open| &*open.call)
    }

    /// False once a caller permit has expired. Work already sent may finish,
    /// but nothing more may be dispatched.
    pub fn active(&self) -> bool {
        self.open
            .as_ref()
            .is_none_or(|open| !open.lost.load(Ordering::Relaxed))
    }

    /// Take over the leases right before sending. Must run inside a runtime.
    pub fn start(&mut self, authorized: Authorized) -> Physical {
        self.start_tracked(authorized, None)
    }

    pub(super) fn start_tracked(
        &mut self,
        authorized: Authorized,
        exchanges: Option<super::vendor::Exchanges>,
    ) -> Physical {
        if let Some((call, permit)) = authorized.call {
            let call = Arc::new(call);
            let lost = Arc::new(AtomicBool::new(false));
            let (settled, costs) = mpsc::unbounded_channel();
            let (report, outcome) = oneshot::channel();
            let sale = Sale {
                store: self.store.clone(),
                accounting: self.accounting.clone(),
                call: call.clone(),
                permit,
                lost: lost.clone(),
            };
            self.open = Some(Open {
                call,
                lost,
                settled,
                finish: Some(Finish {
                    report,
                    task: settle(sale.run(outcome, costs)),
                }),
            });
        }
        self.attempts += 1;
        let (usage, measured) = oneshot::channel();
        let (report, end) = oneshot::channel();
        let attempt = Attempt {
            exchanges,
            store: self.store.clone(),
            accounting: self.accounting.clone(),
            attempt: authorized.attempt,
            permit: authorized.permit,
            ordinal: self.attempts,
            sent_at_ms: now_ms(),
            // Only a plan without a price book can resell costs.
            resale: self
                .call()
                .and_then(|call| call.quote.as_ref())
                .is_some_and(|quote| quote.book.is_none()),
            settled: self.open.as_ref().map(|open| open.settled.clone()),
        };
        Physical {
            refused: false,
            broken: Arc::default(),
            usage: Some(usage),
            report,
            task: settle(attempt.run(end, measured)),
        }
    }

    /// Later candidates can dispatch against the open sale, but only delivery
    /// of the aggregate response can close it. The stream owns this handle.
    pub(crate) fn child(&self, ordinal: u32) -> Self {
        Self {
            store: self.store.clone(),
            accounting: self.accounting.clone(),
            attempts: ordinal,
            open: self.open.as_ref().map(|open| Open {
                call: open.call.clone(),
                lost: open.lost.clone(),
                settled: open.settled.clone(),
                finish: None,
            }),
        }
    }

    pub(crate) async fn deliver_group(
        self,
        response: Response,
        idle: Duration,
    ) -> Result<Response, Error> {
        delivery::deliver(None, self, response, idle).await
    }

    /// End a call that delivered nothing. Waits for its dispatches, so settle
    /// or drop every [`Physical`] first.
    pub async fn fail(self) -> Result<(), Error> {
        self.abort(Outcome::Failed).await
    }

    pub(super) async fn abort(self, outcome: Outcome) -> Result<(), Error> {
        match self.end(outcome) {
            Some(task) => join(task).await,
            None => Ok(()),
        }
    }

    /// Deliver a response assembled from several completed dispatches. The
    /// usage is what the caller receives, not the sum of the upstream work.
    pub async fn respond(
        self,
        usage: Usage,
        response: Response,
        idle: Duration,
    ) -> Result<Response, Error> {
        if let Some(open) = &self.open {
            let _ = open.settled.send(Settled {
                cost: None,
                usage: Some(usage),
            });
        }
        delivery::deliver(None, self, response, idle).await
    }

    fn end(self, outcome: Outcome) -> Option<JoinHandle<Result<(), Error>>> {
        let open = self.open?;
        let finish = open.finish?;
        let _ = finish.report.send(outcome);
        Some(finish.task)
    }
}

pub struct Physical {
    /// The upstream turned the request down, whatever the caller is told.
    pub refused: bool,
    /// The upstream body broke off, even if a conversion ended it in order.
    pub broken: Arc<AtomicBool>,
    usage: Option<oneshot::Sender<Usage>>,
    report: oneshot::Sender<End>,
    task: JoinHandle<Result<Usage, Error>>,
}

impl Physical {
    /// Call once, for the exchange this dispatch was authorized for.
    pub fn metering(&mut self, limit: usize) -> Metering {
        let sender = self.usage.take();
        Metering::new(limit, move |usage| {
            if let Some(sender) = sender {
                let _ = sender.send(usage);
            }
        })
    }

    /// Settle a failed dispatch and release its lease before a retry.
    pub async fn fail(self, evidence: CostEvidence) -> Result<(), Error> {
        let end = End::new(Outcome::Failed, evidence);
        join(self.end(end)).await.map(drop)
    }

    /// A candidate was consumed by the shared response. Account for its
    /// native cost now and include its observed usage in the one caller sale.
    pub(crate) async fn candidate(self) -> Result<(), Error> {
        let mut end = End::new(Outcome::Succeeded, CostEvidence::Metered);
        end.deliver = true;
        join(self.end(end)).await.map(drop)
    }

    /// Settle a conversion step whose result is not delivered itself. Read or
    /// drop its body first. The usage is returned for [`Logical::respond`].
    pub async fn complete(self, evidence: CostEvidence) -> Result<Usage, Error> {
        join(self.end(End::new(Outcome::Succeeded, evidence))).await
    }

    /// Deliver the final response, successful or not. A complete body is
    /// settled before this returns, a streamed one before it ends.
    pub async fn respond(
        self,
        logical: Logical,
        response: Response,
        idle: Duration,
    ) -> Result<Response, Error> {
        delivery::deliver(Some(self), logical, response, idle).await
    }

    fn end(self, mut end: End) -> JoinHandle<Result<Usage, Error>> {
        end.metered = self.usage.is_none();
        let _ = self.report.send(end);
        self.task
    }
}

async fn join<T>(task: JoinHandle<Result<T, Error>>) -> Result<T, Error> {
    match task.await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => Err(Error::Cancelled),
    }
}
