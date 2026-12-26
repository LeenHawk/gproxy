//! Resolve a selected route into a caller quote and per-dispatch cost.
//! Keep the first Call for fallback. Recompute the Attempt for every dispatch.
use super::limits;
use crate::{
    billing::{Identity, policy, pricing, quota},
    metering::Metric,
    store::{self, Store, identity, ledger, supply},
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap, num::NonZeroU32, sync::Arc, time::Duration};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("entry or candidate not authorized")]
    Forbidden,
    #[error("credential unavailable")]
    Unavailable,
    #[error("supplier currency does not match budget")]
    Currency,
    #[error("no applicable price")]
    Unpriced,
    #[error("missing or invalid limit: {0}")]
    Limit(String),
    #[error("unit has not been admitted")]
    Missing,
    #[error(transparent)]
    Store(#[from] store::Error),
    #[error(transparent)]
    Policy(#[from] policy::Error),
    #[error(transparent)]
    Pricing(#[from] pricing::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "BudgetWindow"))]
pub enum Window {
    Calendar(quota::Period),
    FirstUse { seconds: NonZeroU32 },
    Rolling { seconds: NonZeroU32 },
}

impl Window {
    fn resolve(self, at: i64) -> Option<ledger::Period> {
        Some(match self {
            Self::Calendar(period) => {
                let cycle = period.cycle(at)?;
                ledger::Period::Cycle {
                    cycle: cycle.id,
                    ends_at_ms: cycle.ends_at_ms,
                }
            }
            Self::FirstUse { seconds } => ledger::Period::FirstUse {
                length_ms: i64::from(seconds.get()) * 1000,
            },
            Self::Rolling { seconds } => ledger::Period::Rolling {
                length_ms: i64::from(seconds.get()) * 1000,
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Constraint {
    pub scope: quota::Scope,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ConstraintKind"))]
pub enum Kind {
    Budget {
        measure: ledger::Measure,
        maximum: i64,
        enforcement: ledger::Enforcement,
        window: Window,
    },
    Rate {
        maximum: u64,
        seconds: NonZeroU32,
    },
    Concurrent {
        maximum: NonZeroU32,
        ttl_secs: NonZeroU32,
    },
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "Accounting"))]
pub struct Config {
    pub rules: policy::Config,
    pub constraints: BTreeMap<String, Constraint>,
    pub credentials: BTreeMap<String, supply::CredentialPolicy>,
    pub books: Vec<pricing::Edition<pricing::Book>>,
    pub plans: Vec<pricing::Edition<pricing::Plan>>,
}

pub struct Accounting {
    pub policy: policy::Policy,
    pub prices: pricing::Catalog,
    constraints: BTreeMap<String, Constraint>,
    credentials: BTreeMap<String, supply::CredentialPolicy>,
}

impl Config {
    pub fn compile(self) -> Result<Accounting, Error> {
        for rule in self.rules.limits.iter().filter(|r| !r.disabled) {
            let fail = || Error::Limit(rule.id.clone());
            let limit = self.constraints.get(&rule.id).ok_or_else(fail)?;
            let supply = matches!(
                limit.scope,
                quota::Scope::Account | quota::Scope::Credential | quota::Scope::Provider
            );
            if supply != (rule.then == policy::Side::Upstream)
                || matches!(limit.kind, Kind::Budget {maximum, ..} if maximum < 0)
            {
                return Err(fail());
            }
        }
        let policy = policy::Policy::new(self.rules)?;
        Ok(Accounting {
            policy,
            prices: pricing::Catalog::new(self.books, self.plans)?,
            credentials: self.credentials,
            constraints: self.constraints,
        })
    }
}

/// The host verifies the bearer token and passes the scopes it agreed to
/// as a ceiling. A grant must always have this restriction.
impl Accounting {
    /// Move a stored quote to the price in force now. Usage can arrive long
    /// after the dispatch, when the price it was quoted at is gone.
    pub(super) async fn requote_attempt(
        &self,
        store: &Store,
        attempt: &mut ledger::Attempt,
        now_ms: i64,
    ) -> Result<(), Error> {
        let target = (attempt.model.as_deref(), attempt.operation.as_str());
        let unit = (ledger::Side::Cost, attempt.id.as_str());
        self.requote(store, unit, &mut attempt.quote, target, now_ms)
            .await
    }

    pub(super) async fn requote_call(
        &self,
        store: &Store,
        call: &mut ledger::Call,
        now_ms: i64,
    ) -> Result<(), Error> {
        let target = (call.product.as_deref(), call.operation.as_str());
        let unit = (ledger::Side::Sale, call.id.as_str());
        self.requote(store, unit, &mut call.quote, target, now_ms)
            .await
    }

    async fn requote(
        &self,
        store: &Store,
        (side, id): (ledger::Side, &str),
        quote: &mut Option<ledger::Quote>,
        (model, operation): (Option<&str>, &str),
        now_ms: i64,
    ) -> Result<(), Error> {
        let Some(old) = quote else {
            return Ok(());
        };
        let terms = pricing::Quote::deserialize(&old.terms)?;
        let selected = policy::Selected {
            rule: &old.rule_id,
            plan: &terms.plan.id,
        };
        match self.quote(selected, model, operation, now_ms) {
            Ok((_, current)) => {
                *quote = Some(current);
                Ok(())
            }
            Err(error) => {
                let note = "its price was removed before the usage arrived";
                store.mark_unknown(side, id, note, now_ms).await?;
                Err(error)
            }
        }
    }

    pub fn credential_policy(&self, id: &str) -> &supply::CredentialPolicy {
        static DEFAULT: std::sync::LazyLock<supply::CredentialPolicy> =
            std::sync::LazyLock::new(Default::default);
        self.credentials.get(id).unwrap_or(&DEFAULT)
    }

    /// The upstream account of a credential. The administrator's ID is only
    /// unique within a channel and wins over the one in the store.
    pub fn account<'a>(
        &self,
        channel: &str,
        credential: &str,
        state: &'a supply::CredentialState,
    ) -> Option<Cow<'a, supply::Subject>> {
        match &self.credential_policy(credential).account {
            Some(id) => Some(Cow::Owned(supply::Subject::account(&format!(
                "{channel}/{id}"
            )))),
            None => state.account.as_ref().map(Cow::Borrowed),
        }
    }

    pub fn caller<'a>(
        &'a self,
        caller: &'a identity::Caller,
        grant: Option<&'a policy::Ceiling>,
    ) -> Result<policy::Caller<'a>, Error> {
        if caller.identity.grant_id().is_some() != grant.is_some() {
            return Err(Error::Forbidden);
        }
        Ok(self
            .policy
            .restricted(&caller.identity, caller.policy_id.as_deref(), grant)?)
    }
}

/// Values captured while choosing a target. Execute the selection again
/// when the effective native model changes.
pub struct Dispatch<'a> {
    pub id: &'a str,
    pub purpose: &'a str,
    pub parent: Option<&'a str>,
    pub channel: &'a str,
    pub target: &'a super::Target,
    pub at_ms: i64,
    /// Proven maxima, keyed by strict rule ID. Request count is always one.
    pub bounds: &'a BTreeMap<String, i64>,
    pub supply: &'a supply::Supply,
}

/// Only the first dispatch takes a caller reservation. Internal retries
/// and conversion steps carry the original call ID.
pub enum Work<'a> {
    First { id: &'a str, admitted_at_ms: i64 },
    Continue(&'a ledger::Call),
}

pub struct Prepared {
    pub call: Option<ledger::Call>,
    pub attempt: ledger::Attempt,
    /// Acquire once, keep across retries, release at logical completion.
    call_flow: Vec<limits::Limit>,
    /// Release before waiting or choosing the next credential.
    attempt_flow: Vec<limits::Limit>,
    pub rewrites: Vec<String>,
}

/// A caller lease outlives every attempt lease. On fallback keep the first
/// caller lease and release only the attempt lease.
pub struct Authorized {
    pub call: Option<(ledger::Call, limits::Admission)>,
    pub attempt: ledger::Attempt,
    pub permit: limits::Admission,
    pub rewrites: Vec<String>,
}

#[derive(Debug)]
pub enum Refusal {
    CallerLimited,
    Flow(limits::Refusal),
    Budget(Vec<String>),
    Existing,
    Claimed(String),
    Store(store::Error),
}

impl Prepared {
    /// Do not wait for permits that the caller passes on from earlier work.
    pub(super) fn reuse(&mut self, held: &[limits::Admission]) {
        if held.is_empty() {
            return;
        }
        for flow in [&mut self.call_flow, &mut self.attempt_flow] {
            flow.retain(|limit| !held.iter().any(|held| held.covers(limit)));
        }
    }

    /// Acquire short-lived permits before the durable reservation. Nothing
    /// may be sent unless both have succeeded.
    pub async fn admit(
        self,
        store: &Store,
        cache: Arc<dyn crate::cache::Cache>,
    ) -> Result<Authorized, Refusal> {
        let mut call = limits::Admission::acquire(cache.clone(), self.call_flow)
            .await
            .map_err(|error| match error {
                limits::Refusal::Limited(_) => Refusal::CallerLimited,
                other => Refusal::Flow(other),
            })?;
        let admitted = if self.attempt.purpose == "candidate" {
            limits::Admission::acquire_sibling(cache, self.attempt_flow).await
        } else {
            limits::Admission::acquire(cache, self.attempt_flow).await
        };
        let mut permit = match admitted {
            Ok(permit) => permit,
            Err(error) => {
                call.cancel()
                    .await
                    .map_err(|e| Refusal::Flow(limits::Refusal::Backend(e)))?;
                return Err(Refusal::Flow(error));
            }
        };
        let failure = match store.admit(self.call.as_ref(), Some(&self.attempt)).await {
            Ok(ledger::Admission::Opened) => {
                call.dispatched();
                permit.dispatched();
                return Ok(Authorized {
                    call: self.call.map(|work| (work, call)),
                    attempt: self.attempt,
                    permit,
                    rewrites: self.rewrites,
                });
            }
            Ok(ledger::Admission::Refused(limits)) => Refusal::Budget(
                limits
                    .into_iter()
                    .map(|l| l.limit.rule_id.clone())
                    .collect(),
            ),
            Ok(ledger::Admission::Existing) => Refusal::Existing,
            Ok(ledger::Admission::Claimed(owner)) => Refusal::Claimed(owner),
            Err(error) => Refusal::Store(error),
        };
        let attempt_result = permit.cancel().await;
        let caller_result = call.cancel().await;
        attempt_result
            .and(caller_result)
            .map_err(|e| Refusal::Flow(limits::Refusal::Backend(e)))?;
        Err(failure)
    }
}

struct Route<'a> {
    caller: &'a Identity,
    provider: &'a str,
    credential: &'a str,
    account: Option<&'a str>,
    bounds: &'a BTreeMap<String, i64>,
}

impl Accounting {
    fn limits<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
        route: &Route<'_>,
        at: i64,
        flow: &mut Vec<limits::Limit>,
        quote: Option<&pricing::Quote>,
    ) -> Result<Vec<ledger::Limit>, Error> {
        let mut budgets = Vec::new();
        for id in ids {
            let invalid = || Error::Limit(id.to_owned());
            let constraint = self.constraints.get(id).ok_or_else(invalid)?;
            if constraint.scope == quota::Scope::Account && route.account.is_none() {
                // Another credential may still serve the request.
                tracing::warn!(
                    limit = id,
                    credential = route.credential,
                    "credential refused, its upstream account is unknown"
                );
                return Err(Error::Unavailable);
            }
            let subject = constraint
                .scope
                .subject(
                    route.caller,
                    route.provider,
                    route.credential,
                    route.account,
                )
                .ok_or_else(invalid)?;
            let key = || {
                format!(
                    "billing/{}",
                    serde_json::to_string(&(id, subject)).expect("string IDs")
                )
            };
            match &constraint.kind {
                Kind::Rate { maximum, seconds } => flow.push(limits::Limit::Rate {
                    key: key(),
                    units: 1,
                    ceiling: *maximum,
                    period: Duration::from_secs(seconds.get().into()),
                }),
                Kind::Concurrent { maximum, ttl_secs } => flow.push(limits::Limit::Concurrent {
                    key: key(),
                    limit: maximum.get(),
                    ttl: Duration::from_secs(ttl_secs.get().into()),
                }),
                Kind::Budget {
                    measure,
                    maximum,
                    enforcement,
                    window,
                } => {
                    if let ledger::Measure::Money(unit) = measure
                        && *enforcement != ledger::Enforcement::Notify
                    {
                        let quote = quote.ok_or(Error::Unpriced)?;
                        match self.prices.currency(quote)? {
                            pricing::Currency::Free => continue,
                            pricing::Currency::Unit(currency) if currency == unit => (),
                            _ => return Err(invalid()),
                        }
                    }
                    let amount = match (measure, enforcement) {
                        (ledger::Measure::Quantity(Metric::Requests), _) => 1,
                        (_, ledger::Enforcement::Strict) => *route
                            .bounds
                            .get(id)
                            .filter(|n| **n >= 0)
                            .ok_or_else(invalid)?,
                        _ => 0,
                    };
                    budgets.push(ledger::Limit {
                        rule_id: id.to_owned(),
                        subject: serde_json::to_string(&subject)?,
                        measure: measure.clone(),
                        period: window.resolve(at).ok_or_else(invalid)?,
                        maximum: *maximum,
                        enforcement: *enforcement,
                        amount,
                    });
                }
            }
        }
        Ok(budgets)
    }

    fn quote(
        &self,
        selected: policy::Selected<'_>,
        model: Option<&str>,
        operation: &str,
        at: i64,
    ) -> Result<(pricing::Quote, ledger::Quote), Error> {
        let quote = self.prices.quote(selected.plan, model, operation, at)?;
        let book = quote
            .card
            .as_ref()
            .map(|c| {
                Ok::<_, pricing::Error>((
                    c.book.id.clone(),
                    i64::try_from(c.book.version).map_err(|_| pricing::Error::Overflow)?,
                ))
            })
            .transpose()?;
        let stored = ledger::Quote {
            rule_id: selected.rule.into(),
            book,
            terms: serde_json::to_value(&quote)?,
        };
        Ok((quote, stored))
    }
}

impl Accounting {
    /// Resolve the effective, post-rewrite target. Call once per selected
    /// dispatch, after planning. No balance or permit is changed by this step.
    pub fn prepare<'a>(
        &self,
        rules: &policy::Applicable<'_, 'a>,
        work: Work<'_>,
        dispatch: Dispatch<'a>,
    ) -> Result<Prepared, Error> {
        let Dispatch {
            id,
            purpose,
            parent,
            channel,
            target,
            at_ms,
            bounds,
            supply,
        } = dispatch;
        let request = rules.request();
        let caller = request.caller();
        let operation = request.operation();
        let product = request.model();
        let identity = caller.identity();
        let native = target.operation.kind().as_str();
        let credential = target.credential_id.as_str();
        let candidate = request
            .authorize(policy::Candidate {
                provider: &target.provider,
                channel,
                upstream_model: target.model.as_deref(),
            })
            .map_err(|_| Error::Forbidden)?;
        if !caller.can_use_credential(credential) {
            return Err(Error::Forbidden);
        }
        let state = supply
            .target(supply::Target {
                credential_id: credential,
                model: target.model.as_deref(),
                operation: native,
            })
            .ok_or(Error::Unavailable)?;
        if state
            .block(self.credential_policy(credential), at_ms)
            .is_some()
        {
            return Err(Error::Unavailable);
        }
        let account = self.account(channel, credential, state.credential());
        let account = account.as_deref().map(supply::Subject::as_str);
        let route = Route {
            caller: identity,
            provider: &target.provider,
            credential,
            account,
            bounds,
        };
        let mut call_flow = Vec::new();
        let mut attempt_flow = Vec::new();
        let groups = request.group_refs(&candidate);
        let (call_id, call) = match work {
            Work::Continue(original) => {
                if &original.identity != identity
                    || original.operation != operation
                    || original.product.as_deref() != product
                {
                    return Err(Error::Forbidden);
                }
                (original.id.clone(), None)
            }
            Work::First { id, admitted_at_ms } => {
                let offer = rules.quote(&candidate);
                let (price, quote) = self.quote(
                    offer.price.ok_or(Error::Unpriced)?,
                    product,
                    operation,
                    admitted_at_ms,
                )?;
                let limits = self.limits(
                    rules.limits().into_iter().chain(offer.limits),
                    &route,
                    admitted_at_ms,
                    &mut call_flow,
                    Some(&price),
                )?;
                let call = ledger::Call {
                    id: id.into(),
                    identity: identity.clone(),
                    product: product.map(str::to_owned),
                    operation: operation.into(),
                    provider: Some(target.provider.clone()),
                    groups: ledger::Groups {
                        users: groups.users.clone(),
                        providers: groups.providers.clone(),
                        models: groups.public_models,
                    },
                    quote: Some(quote),
                    admitted_at_ms,
                    claim: None,
                    limits,
                    details: serde_json::json!({"revision":groups.revision,"permission":candidate.rule()}),
                };
                (id.into(), Some(call))
            }
        };
        // A conversion can dispatch a different operation. Apply that
        // operation's authorization and supply terms without changing the sale.
        let converted;
        let native_rules;
        let dispatch_rules = if native == operation {
            rules
        } else {
            converted = caller
                .request(native, product)
                .map_err(|_| Error::Forbidden)?;
            converted
                .authorize(candidate.candidate())
                .map_err(|_| Error::Forbidden)?;
            native_rules = converted.applicable();
            &native_rules
        };
        let cost = dispatch_rules.dispatch(&candidate, credential);
        let priced = cost
            .cost
            .map(|selection| self.quote(selection, target.model.as_deref(), native, at_ms))
            .transpose()?;
        let limits = self.limits(
            cost.limits,
            &route,
            at_ms,
            &mut attempt_flow,
            priced.as_ref().map(|(price, _)| price),
        )?;
        let attempt = ledger::Attempt {
            id: id.into(),
            call_id: Some(call_id),
            identity: Some(identity.clone()),
            parent_id: parent.map(str::to_owned),
            purpose: purpose.into(),
            provider: target.provider.clone(),
            credential_id: credential.into(),
            account_id: account.map(str::to_owned),
            model: target.model.clone(),
            operation: native.into(),
            groups: ledger::Groups {
                users: groups.users,
                providers: groups.providers,
                models: groups.upstream_models,
            },
            quote: priced.map(|(_, quote)| quote),
            dispatched_at_ms: at_ms,
            claim: None,
            limits,
            details: serde_json::json!({"revision":groups.revision,"permission":candidate.rule()}),
        };
        Ok(Prepared {
            call,
            attempt,
            call_flow,
            attempt_flow,
            rewrites: dispatch_rules
                .rewrites(&candidate)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        })
    }
}

/// One cumulative report. A correction has a fresh ID and higher version.
pub struct Observation<'a> {
    pub id: &'a str,
    pub version: i64,
    pub outcome: ledger::Outcome,
    pub finished_at_ms: i64,
    pub evidence: pricing::Evidence<'a>,
}

/// Only a definitive refusal or other proof of zero usage is Unconsumed.
/// A timeout alone is not such proof.
pub enum CostEvidence {
    Metered,
    Confirmed(pricing::Money),
    Unconsumed,
}

/// Set record.id to the stable attempt ID. The upstream_id can identify a shared connection.
pub struct UpstreamObservation<'a> {
    pub record: &'a store::UsageRecord,
    pub version: i64,
    pub outcome: ledger::Outcome,
    pub observation_id: &'a str,
    pub cost: CostEvidence,
}

impl Accounting {
    fn settlement(
        &self,
        quote: Option<&ledger::Quote>,
        report: Observation<'_>,
        confirmed: Option<pricing::Money>,
        consumed: bool,
        limits: &[ledger::Limit],
    ) -> Result<ledger::Settlement, Error> {
        use pricing::{Source, Status};
        let mut quantities = if consumed {
            report.evidence.usage.quantities.clone()
        } else {
            BTreeMap::new()
        };
        quantities.insert(Metric::Requests, 1);
        let mut priced = if consumed {
            quote
                .map(|quote| {
                    let terms = pricing::Quote::deserialize(&quote.terms)?;
                    Ok::<_, Error>(self.prices.charge(&terms, &report.evidence)?)
                })
                .transpose()?
        } else {
            None
        };
        if let Some(money) = confirmed {
            if limits.iter().any(|l| l.enforcement != ledger::Enforcement::Notify && matches!(&l.measure,ledger::Measure::Money(currency) if *currency!=money.currency)) {
                return Err(Error::Currency);
            }
            priced = Some(pricing::Charge::confirmed(money, priced));
        }
        let charge = match &priced {
            _ if !consumed || priced.as_ref().is_some_and(|p| p.status == Status::Free) => {
                Some(ledger::Charge::Free)
            }
            Some(price) => price.amount.as_ref().map(|amount| ledger::Charge::Amount {
                currency: amount.currency.clone(),
                nanos: amount.nanos,
                basis: match price.source {
                    Source::Provider => ledger::Basis::Confirmed,
                    Source::Subscription => ledger::Basis::Estimated,
                    _ if price.estimate.is_some() => ledger::Basis::Estimated,
                    _ => ledger::Basis::Contract,
                },
            }),
            None => None,
        };
        let needs_usage = limits
            .iter()
            .any(|l| matches!(&l.measure,ledger::Measure::Quantity(m) if *m != Metric::Requests));
        let usage_complete =
            report.evidence.usage.completeness == crate::metering::Completeness::Complete;
        let complete = !consumed
            || ((!needs_usage || usage_complete)
                && priced.as_ref().map_or(usage_complete, |p| {
                    !matches!(p.status, Status::Unknown | Status::Partial)
                }));
        Ok(ledger::Settlement {
            observation_id: report.id.into(),
            version: report.version,
            complete,
            outcome: report.outcome,
            finished_at_ms: report.finished_at_ms,
            charge,
            quantities,
            components: serde_json::to_value(priced)?,
        })
    }

    /// The caller supplies *delivered* quantities. A failed dispatch that
    /// delivered nothing can still have a separate upstream cost.
    pub async fn settle_call(
        &self,
        store: &Store,
        call: &ledger::Call,
        report: Observation<'_>,
        now_ms: i64,
    ) -> Result<ledger::Receipt, Error> {
        let delivered = matches!(
            report.outcome,
            ledger::Outcome::Succeeded | ledger::Outcome::Partial
        );
        let settlement =
            self.settlement(call.quote.as_ref(), report, None, delivered, &call.limits)?;
        store
            .settle(ledger::Side::Sale, &call.id, &settlement, None, now_ms)
            .await?
            .ok_or(Error::Missing)
    }

    /// Commit the exact metering record together with the attempt and its
    /// window movements. The server assigns the record's owner.
    pub async fn settle_attempt(
        &self,
        store: &Store,
        attempt: &ledger::Attempt,
        observation: UpstreamObservation<'_>,
        now_ms: i64,
    ) -> Result<ledger::Receipt, Error> {
        let UpstreamObservation {
            record,
            version,
            outcome,
            observation_id,
            cost,
        } = observation;
        let report = Observation {
            id: observation_id,
            version,
            outcome,
            finished_at_ms: record.ended_at_ms,
            evidence: pricing::Evidence::new(&record.usage),
        };
        let (confirmed, consumed) = match cost {
            CostEvidence::Metered => (None, true),
            CostEvidence::Confirmed(money) => (Some(money), true),
            CostEvidence::Unconsumed => (None, false),
        };
        let settlement = match self.settlement(
            attempt.quote.as_ref(),
            report,
            confirmed,
            consumed,
            &attempt.limits,
        ) {
            Err(Error::Currency) => {
                store
                    .mark_unknown(
                        ledger::Side::Cost,
                        &attempt.id,
                        "supplier currency differs from budget",
                        now_ms,
                    )
                    .await?;
                return Err(Error::Currency);
            }
            result => result?,
        };
        store
            .settle(
                ledger::Side::Cost,
                &attempt.id,
                &settlement,
                Some(record),
                now_ms,
            )
            .await?
            .ok_or(Error::Missing)
    }
}
