//! Settlement of one HTTP call and the upstream dispatches made for it.
//!
//! A [`Logical`] holds the caller's lease, a [`Physical`] one upstream lease and
//! its cost. Each has its own task, which starts with the lease and outlives the
//! handle. Dropping a handle settles it as cancelled, and a caller that stops
//! waiting does not stop the settlement. The caller's lease ends after the last
//! dispatch.
mod delivery;
mod recovery;
mod unit;
pub use recovery::{Resolution, reconcile};
pub(super) mod video;

use super::{
    Metering,
    accounting::{Accounting, Authorized, Call, CostEvidence},
    capture::now_ms,
};
use crate::{
    Error,
    metering::Usage,
    store::{Store, ledger::Outcome},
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
use unit::{Attempt, Caller, End};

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
    call: Arc<Call>,
    lost: Arc<AtomicBool>,
    /// The caller's lease is kept until every copy is dropped.
    running: mpsc::Sender<()>,
    task: Option<JoinHandle<Result<(), Error>>>,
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
    pub fn call(&self) -> Option<&Call> {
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
            let (running, done) = mpsc::channel(1);
            let caller = Caller {
                id: call.id.clone(),
                permit,
                lost: lost.clone(),
            };
            self.open = Some(Open {
                call,
                lost,
                running,
                task: Some(settle(caller.run(done))),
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
            _running: self.open.as_ref().map(|open| open.running.clone()),
        };
        Physical {
            refused: false,
            broken: Arc::default(),
            usage: Some(usage),
            report,
            task: settle(attempt.run(end, measured)),
        }
    }

    /// Later candidates can dispatch for the open call, but only delivery of the
    /// aggregate response can close it. The stream owns this handle.
    pub(crate) fn child(&self, ordinal: u32) -> Self {
        Self {
            store: self.store.clone(),
            accounting: self.accounting.clone(),
            attempts: ordinal,
            open: self.open.as_ref().map(|open| Open {
                call: open.call.clone(),
                lost: open.lost.clone(),
                running: open.running.clone(),
                task: None,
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
    pub async fn close(self) -> Result<(), Error> {
        match self.end() {
            Some(task) => join(task).await,
            None => Ok(()),
        }
    }

    fn end(self) -> Option<JoinHandle<Result<(), Error>>> {
        self.open?.task
    }
}

pub struct Physical {
    /// The upstream turned the request down, whatever the caller is told.
    pub refused: bool,
    /// The upstream body broke off, even if a conversion ended it in order.
    pub broken: Arc<AtomicBool>,
    usage: Option<oneshot::Sender<Usage>>,
    report: oneshot::Sender<End>,
    task: JoinHandle<Result<(), Error>>,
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
        join(self.end(end)).await
    }

    /// Settle a dispatch whose result was used. Read or drop its body first.
    pub async fn complete(self, evidence: CostEvidence) -> Result<(), Error> {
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

    fn end(self, mut end: End) -> JoinHandle<Result<(), Error>> {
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
