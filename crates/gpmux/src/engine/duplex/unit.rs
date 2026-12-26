//! Each billing unit has a task that owns its permits and ledger rows until
//! they are settled. It outlives the socket, so a disconnect loses nothing
//! that was already observed.
use super::{Context, Signal, reconnect, wire::close};
use crate::{
    Error,
    billing::pricing,
    engine::{
        Target,
        access::attribution,
        accounting::{
            self, Authorized, CostEvidence, Dispatch, Observation, Prepared, Refusal,
            UpstreamObservation, Work,
        },
        capture::now_ms,
        execution::new_id,
        limits::{self, Admission},
    },
    metering::{SocketUnit, Usage},
    observability::Timing,
    store::{
        self, UsageRecord,
        identity::Caller,
        ledger::{self, Attempt, Call, LedgerAccess, Outcome, Side},
        supply::Supply,
    },
};
use serde::Deserialize;
use std::{
    sync::{Arc, MutexGuard, PoisonError, atomic::Ordering},
    time::Duration,
};
use tokio::{sync::oneshot, time::sleep};

const HEARTBEAT: Duration = Duration::from_secs(60);
const LAST_RETRY: Duration = Duration::from_secs(300);

/// A native ID that several connections to one session can report.
pub(super) type Native = (&'static str, String);

pub(super) struct Open {
    pub purpose: &'static str,
    /// A helper model instead of the one of the connection.
    pub model: Option<String>,
    pub parent: Option<String>,
    pub native: Option<Native>,
    /// The provider began on its own and may already have a cost.
    pub started: bool,
}

impl Open {
    pub fn new(purpose: &'static str) -> Self {
        Self {
            purpose,
            model: None,
            parent: None,
            native: None,
            started: false,
        }
    }

    pub fn started(purpose: &'static str) -> Self {
        Self {
            started: true,
            ..Self::new(purpose)
        }
    }
}

pub(super) struct Evidence {
    pub unit: Option<SocketUnit>,
    pub usage: Usage,
    pub timing: Timing,
    pub outcome: Outcome,
    /// False only if the provider certainly did no work for this unit.
    pub consumed: bool,
    /// Keep the permits for the response that continues this one.
    pub reserve: bool,
    /// The unit that another connection opened for the same work.
    pub owner: Option<String>,
}

type End = (Evidence, oneshot::Sender<()>);

/// Dropping it leaves the unit to be resolved from other evidence.
pub(super) struct Unit {
    pub id: String,
    /// The provider account, or the credential if that is not known.
    account: String,
    /// Admission failed for work that had already begun. The connection has to
    /// end, but the cost is still recorded.
    pub refused: Option<Error>,
    end: oneshot::Sender<End>,
}

impl Unit {
    /// Hand over the evidence at once. Wait for the result if the next turn
    /// has to see the new balance and the free permits.
    pub fn end(self, evidence: Evidence) -> impl Future<Output = ()> + Send {
        let (done, settled) = oneshot::channel();
        let _ = self.end.send((evidence, done));
        async {
            let _ = settled.await;
        }
    }
}

struct Active {
    /// None if the caller was not allowed to incur this cost.
    call: Option<Call>,
    attempt: Attempt,
    permits: Vec<Admission>,
    /// Opened by another connection that reported this work first.
    resumed: bool,
}

fn account(attempt: &Attempt) -> &str {
    attempt
        .account_id
        .as_ref()
        .unwrap_or(&attempt.credential_id)
}

fn stored(error: store::Error) -> Error {
    Error::Accounting(error.into())
}

fn refused(refusal: Refusal) -> Error {
    match refusal {
        Refusal::CallerLimited
        | Refusal::Flow(limits::Refusal::Limited(_))
        | Refusal::Budget(_) => Error::Limit,
        Refusal::Flow(limits::Refusal::Backend(error)) => {
            tracing::warn!(%error, "permits unavailable");
            Error::Unavailable
        }
        Refusal::Existing | Refusal::Claimed(_) => stored(store::Error::Conflict),
        Refusal::Store(error) => stored(error),
    }
}

impl Context {
    /// None if another caller already accounts for this work.
    pub async fn open(self: &Arc<Self>, open: Open) -> Result<Option<Unit>, Error> {
        let (reply, opened) = oneshot::channel();
        tokio::spawn(self.clone().run(open, reply));
        opened.await.unwrap_or(Err(Error::Cancelled))
    }

    async fn run(self: Arc<Self>, open: Open, reply: oneshot::Sender<Result<Option<Unit>, Error>>) {
        let started = open.started;
        let session = open.purpose == "session";
        let (active, refused) = match self.admit(open).await {
            Ok(Some(admitted)) => admitted,
            other => {
                let _ = reply.send(other.map(|_| None));
                return;
            }
        };
        if !session {
            self.running.fetch_add(1, Ordering::AcqRel);
        }
        let attempt = &active.attempt;
        let (end, mut ended) = oneshot::channel();
        let unit = Unit {
            id: attempt.id.clone(),
            account: account(attempt).to_owned(),
            refused,
            end,
        };
        // Without a receiver the frame was never forwarded.
        let consumed = reply.send(Ok(Some(unit))).is_ok() || started;
        if consumed && let Err(error) = self.store.mark_sent(&attempt.id, now_ms()).await {
            tracing::warn!(attempt = %attempt.id, %error, "dispatch not recorded");
        }
        let interval = active
            .permits
            .iter()
            .filter_map(Admission::renewal_interval)
            .fold(HEARTBEAT, Ord::min);
        let end = loop {
            tokio::select! {
                biased;
                end = &mut ended => break end.ok(),
                () = sleep(interval) => {}
            }
            let halt = if !self.keep(&active).await {
                close(&Error::Limit)
            } else if session && self.expired() {
                // The clock has no next turn that could be refused.
                reconnect()
            } else {
                continue;
            };
            tokio::select! {
                biased;
                end = &mut ended => break end.ok(),
                _ = self.signals.send(Signal::Reply(halt)) => {}
            }
        };
        // The last event of this unit is delivered before the signal is read.
        // Never wait here, the reader may be waiting for the settlement.
        if !session && self.running.fetch_sub(1, Ordering::AcqRel) == 1 && self.retired() {
            let _ = self.signals.try_send(Signal::Reply(reconnect()));
        }
        let (evidence, done) = end.unzip();
        let evidence = evidence.unwrap_or_else(|| Evidence {
            unit: None,
            usage: unmeasured(),
            timing: Timing::default(),
            outcome: Outcome::Cancelled,
            consumed,
            reserve: false,
            owner: None,
        });
        self.settle(active, evidence, done).await;
    }

    /// False once a permit was lost and may belong to somebody else.
    async fn keep(&self, active: &Active) -> bool {
        let now = now_ms();
        let attempt = &active.attempt.id;
        let touched = async {
            self.store.touch(Side::Cost, &[attempt], now).await?;
            match &active.call {
                Some(call) => self.store.touch(Side::Sale, &[&call.id], now).await,
                None => Ok(()),
            }
        };
        if let Err(error) = touched.await {
            tracing::warn!(%attempt, %error, "cannot mark unit as alive");
        }
        for permit in &active.permits {
            match permit.renew().await {
                Ok(true) => {}
                Ok(false) => return false,
                Err(error) => tracing::warn!(%attempt, %error, "cannot renew permit"),
            }
        }
        true
    }

    pub(super) fn reserved(&self) -> MutexGuard<'_, Vec<Admission>> {
        self.reserved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn verify(&self) -> Result<Caller, Error> {
        let verified = self.entrance.verify(&self.store).await?;
        if verified.caller.identity != self.caller.identity || verified.grant != self.grant {
            return Err(Error::Forbidden);
        }
        Ok(verified.caller)
    }

    /// The error is set for work that goes on record without being allowed.
    async fn admit(&self, open: Open) -> Result<Option<(Active, Option<Error>)>, Error> {
        let now = now_ms();
        let mut record = open.started.then(|| self.unpriced(&open, now));
        let refusal = match self.license(&open, now, record.as_mut()).await {
            Ok(active) => return Ok(active.map(|active| (active, None))),
            Err(refusal) => refusal,
        };
        let Some(mut attempt) = record else {
            return Err(refusal);
        };
        attempt.call_id = None;
        attempt.limits.clear();
        attempt.claim = open
            .native
            .map(|native| self.claim(account(&attempt), &native));
        attempt.details["refused"] = refusal.to_string().into();
        match self.store.admit(None, Some(&attempt)).await {
            Ok(ledger::Admission::Opened) => {}
            Ok(ledger::Admission::Claimed(owner)) => {
                // Its owner was admitted, so only the caller can be at fault.
                let refusal = matches!(refusal, Error::Forbidden).then_some(refusal);
                let active = self.resume(&owner).await?;
                return match (active, refusal) {
                    (None, Some(refusal)) => Err(refusal),
                    (active, refusal) => Ok(active.map(|active| (active, refusal))),
                };
            }
            other => {
                tracing::error!(
                    connection = %self.connection_id, claim = ?attempt.claim, %refusal,
                    result = ?other, "cost of refused work not recorded"
                );
                return Err(refusal);
            }
        }
        let active = Active {
            call: None,
            attempt,
            permits: Vec::new(),
            resumed: false,
        };
        Ok(Some((active, Some(refusal))))
    }

    /// Fills in `record` as far as the attempt is known before a refusal.
    async fn license(
        &self,
        open: &Open,
        now: i64,
        mut record: Option<&mut Attempt>,
    ) -> Result<Option<Active>, Error> {
        let credential = [self.target.credential_id.as_str()];
        let (caller, supply) = tokio::join!(self.verify(), self.store.supply(&credential));
        let caller = match caller {
            Err(error) if !open.started => return Err(error),
            caller => caller,
        };
        let mut supply = supply.map_err(stored)?;
        if let Some(record) = record.as_deref_mut() {
            // Limits and cooldowns keep new work away. This is already running.
            supply.limits.clear();
            for state in supply.credentials.values_mut() {
                state.failures.clear();
                state.invalid = None;
                record.account_id = state.account.as_ref().map(|a| a.as_str().to_owned());
            }
        }
        let known = caller.as_ref().unwrap_or(&self.caller);
        let mut prepared = self.prepare(known, &supply, open, now)?;
        let attempt = &mut prepared.attempt;
        if let Some(native) = &open.native {
            attempt.claim = Some(self.claim(account(attempt), native));
        }
        if let Some(record) = record {
            record.clone_from(attempt);
        }
        caller?;
        // Helpers and warm-ups only report on work that was admitted before.
        if self.retired() && (!open.started || open.purpose == "primary") {
            return Err(Error::Unavailable);
        }
        let reserved = match open.purpose {
            "primary" => std::mem::take(&mut *self.reserved()),
            _ => Vec::new(),
        };
        prepared.reuse(&reserved);
        match prepared.admit(&self.store, self.cache.clone()).await {
            Ok(Authorized {
                call,
                attempt,
                permit,
                ..
            }) => {
                let (call, caller_permit) = call.unzip();
                Ok(Some(Active {
                    call,
                    attempt,
                    permits: caller_permit
                        .into_iter()
                        .chain([permit])
                        .chain(reserved)
                        .collect(),
                    resumed: false,
                }))
            }
            Err(Refusal::Claimed(owner)) => self.resume(&owner).await,
            Err(refusal) => Err(refused(refusal)),
        }
    }

    /// Go on with the unit that another connection opened for the same work.
    async fn resume(&self, owner: &str) -> Result<Option<Active>, Error> {
        let unit = self.load(owner).await.map_err(stored)?;
        Ok(unit.map(|(call, attempt)| Active {
            call,
            attempt,
            permits: Vec::new(),
            resumed: true,
        }))
    }

    /// What the connection itself knows about work of the provider.
    fn unpriced(&self, open: &Open, now: i64) -> Attempt {
        Attempt {
            id: new_id(),
            call_id: None,
            identity: Some(self.caller.identity.clone()),
            parent_id: open.parent.clone(),
            purpose: open.purpose.into(),
            provider: self.target.provider.clone(),
            credential_id: self.target.credential_id.clone(),
            account_id: None,
            model: open.model.clone().or_else(|| self.target.model.clone()),
            operation: self.target.operation.kind().as_str().into(),
            groups: Default::default(),
            quote: None,
            dispatched_at_ms: now,
            claim: None,
            limits: Vec::new(),
            details: serde_json::json!({}),
        }
    }

    fn prepare(
        &self,
        caller: &Caller,
        supply: &Supply,
        open: &Open,
        now: i64,
    ) -> Result<Prepared, Error> {
        let helper = open.model.as_ref().map(|model| Target {
            model: Some(model.clone()),
            ..self.target.clone()
        });
        let target = helper.as_ref().unwrap_or(&self.target);
        let product = open.model.as_deref().or(self.product.as_deref());
        let (call, attempt) = (new_id(), new_id());
        let caller = self
            .accounting
            .caller(caller, self.grant.as_ref())
            .map_err(Error::Accounting)?;
        let request = caller
            .request(self.source.kind().as_str(), product)
            .map_err(|_| Error::Forbidden)?;
        let work = Work::First {
            id: &call,
            admitted_at_ms: now,
        };
        let dispatch = Dispatch {
            id: &attempt,
            purpose: open.purpose,
            parent: open.parent.as_deref(),
            channel: &self.channel,
            target,
            at_ms: now,
            bounds: &self.bounds,
            supply,
        };
        self.accounting
            .prepare(&request.applicable(), work, dispatch)
            .map_err(|error| match error {
                accounting::Error::Forbidden => Error::Forbidden,
                accounting::Error::Unavailable => Error::Unavailable,
                error => Error::Accounting(error),
            })
    }

    fn claim(&self, account: &str, (kind, id): &Native) -> String {
        serde_json::to_string(&(&self.target.provider, account, kind, id)).expect("strings only")
    }

    /// Bind the ID that the provider assigned. Returns the unit of the
    /// connection that reported it first, unless that is this one.
    pub async fn identify(&self, unit: &Unit, native: Native) -> Option<String> {
        let key = self.claim(&unit.account, &native);
        match self.store.claim(Side::Cost, &unit.id, &key).await {
            Ok(owner) => (owner != unit.id).then_some(owner),
            Err(error) => {
                tracing::warn!(attempt = %unit.id, %error, "native ID not bound");
                None
            }
        }
    }

    async fn settle(&self, active: Active, evidence: Evidence, done: Option<oneshot::Sender<()>>) {
        let (id, at) = (new_id(), now_ms());
        let Active {
            call,
            attempt,
            permits,
            resumed,
        } = active;
        // Without news the unit stays as the other connection left it.
        if resumed && evidence.usage.quantities.is_empty() {
            return;
        }
        let mut result = self
            .record(call.as_ref(), &attempt, resumed, &evidence, &id, at)
            .await;
        if evidence.reserve && !self.signals.is_closed() {
            // Without a renewal they expire if no response follows.
            self.reserved().extend(permits);
        } else {
            for permit in permits {
                if let Err(error) = permit.finish().await {
                    tracing::warn!(attempt = %attempt.id, %error, "permit not released");
                }
            }
        }
        drop(done);
        // The same observation can be posted again without counting twice.
        let mut delay = Duration::from_secs(1);
        while let Err(error) = result {
            let lost = matches!(error, accounting::Error::Store(store::Error::Database(_)));
            if !lost || delay > LAST_RETRY {
                tracing::error!(
                    attempt = %attempt.id, %error, "usage not settled"
                );
                return;
            }
            sleep(delay).await;
            delay *= 4;
            result = self
                .record(call.as_ref(), &attempt, resumed, &evidence, &id, at)
                .await;
        }
    }

    async fn record(
        &self,
        call: Option<&Call>,
        attempt: &Attempt,
        resumed: bool,
        evidence: &Evidence,
        id: &str,
        at: i64,
    ) -> Result<(), accounting::Error> {
        let own = evidence.owner.is_none();
        let resumed = resumed.then_some(&attempt.id);
        let Some(owner) = evidence.owner.as_ref().or(resumed) else {
            return self.post(call, attempt, evidence, id, at).await;
        };
        // Quantities are totals of the native object. The latest one counts,
        // from whichever connection it comes.
        let posted = if evidence.usage.quantities.is_empty() {
            Ok(())
        } else {
            self.resettle(owner, evidence, id, at).await
        };
        if own {
            return posted;
        }
        let unused = Evidence {
            unit: evidence.unit.clone(),
            usage: unmeasured(),
            timing: evidence.timing.clone(),
            outcome: Outcome::Cancelled,
            consumed: false,
            reserve: false,
            owner: None,
        };
        self.post(call, attempt, &unused, id, at).await.and(posted)
    }

    /// Work that another connection opened, at the price in force now.
    async fn resettle(
        &self,
        owner: &str,
        evidence: &Evidence,
        id: &str,
        at: i64,
    ) -> Result<(), accounting::Error> {
        let Some((mut call, mut attempt)) = self.load(owner).await? else {
            return Ok(());
        };
        let (accounting, store) = (&self.accounting, &self.store);
        let cost = accounting.requote_attempt(store, &mut attempt, at).await;
        if let Some(call) = &mut call {
            accounting.requote_call(store, call, at).await?;
        }
        cost?;
        self.post(call.as_ref(), &attempt, evidence, id, at).await
    }

    async fn post(
        &self,
        call: Option<&Call>,
        attempt: &Attempt,
        evidence: &Evidence,
        id: &str,
        at: i64,
    ) -> Result<(), accounting::Error> {
        let record = UsageRecord {
            exchanges: Vec::new(),
            id: attempt.id.clone(),
            upstream_id: self.connection_id.clone(),
            downstream_ids: attempt.call_id.iter().cloned().collect(),
            identity: attribution(&self.caller.identity),
            provider: attempt.provider.clone(),
            credential_id: attempt.credential_id.clone(),
            operation: attempt.operation.clone(),
            model: attempt.model.clone(),
            attempt: None,
            started_at_ms: attempt.dispatched_at_ms,
            ended_at_ms: at,
            timing: evidence.timing.clone(),
            unit: evidence.unit.clone(),
            usage: evidence.usage.clone(),
        };
        let cost = UpstreamObservation {
            record: &record,
            version: at,
            outcome: evidence.outcome,
            observation_id: id,
            cost: if evidence.consumed {
                CostEvidence::Metered
            } else {
                CostEvidence::Unconsumed
            },
        };
        let accounting = &self.accounting;
        let cost = accounting
            .settle_attempt(&self.store, attempt, cost, at)
            .await;
        if let Some(call) = call {
            // Only a plan without a price book resells costs.
            let resale = call
                .quote
                .as_ref()
                .is_some_and(|quote| quote.book.is_none());
            let charge = attempt.quote.as_ref().filter(|_| resale).and_then(|quote| {
                let terms = pricing::Quote::deserialize(&quote.terms).ok()?;
                let measured = pricing::Evidence::new(&record.usage);
                accounting.prices.charge(&terms, &measured).ok()
            });
            let costs = charge.as_ref().map(|charge| pricing::Cost {
                unit: &attempt.id,
                kind: &attempt.purpose,
                charge,
                share: pricing::Share::WHOLE,
            });
            let sale = Observation {
                id,
                version: at,
                outcome: evidence.outcome,
                finished_at_ms: at,
                evidence: pricing::Evidence {
                    costs: costs.as_slice(),
                    ..pricing::Evidence::new(&record.usage)
                },
            };
            accounting.settle_call(&self.store, call, sale, at).await?;
        }
        cost.map(|_| ())
    }

    /// A unit of the same caller. Never add to the bill of another one.
    async fn load(&self, id: &str) -> Result<Option<(Option<Call>, Attempt)>, store::Error> {
        let access = LedgerAccess::Operator;
        let Some(cost) = self.store.ledger_unit(access, Side::Cost, id).await? else {
            return Ok(None);
        };
        let cost = cost.unit;
        if cost.identity.as_ref() != Some(&self.caller.identity) {
            tracing::warn!(
                connection = %self.connection_id, attempt = %id, "work belongs to another caller"
            );
            return Ok(None);
        }
        let call = match &cost.call_id {
            Some(id) => self.store.ledger_unit(access, Side::Sale, id).await?,
            None => None,
        };
        let call = call.map(|sale| sale.unit.into_call()).transpose()?;
        let attempt = cost.into_attempt()?;
        Ok(Some((call, attempt)))
    }
}

pub(super) fn unmeasured() -> Usage {
    Usage {
        request: Default::default(),
        response_model: None,
        actual_service_tier: None,
        actual_size: None,
        actual_quality: None,
        video_job_id: None,
        quantities: Default::default(),
        reported: Default::default(),
        completeness: crate::metering::Completeness::Missing,
    }
}
