//! Resolve a selected route into the price and limits of one dispatch, and
//! turn its usage into a cost.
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
    pub books: Vec<pricing::Named<pricing::Book>>,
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
            if limit.scope.supply() != (rule.then == policy::Side::Upstream)
                || matches!(limit.kind, Kind::Budget {maximum, ..} if maximum < 0)
            {
                return Err(fail());
            }
        }
        let policy = policy::Policy::new(self.rules)?;
        Ok(Accounting {
            policy,
            prices: pricing::Catalog::new(self.books)?,
            credentials: self.credentials,
            constraints: self.constraints,
        })
    }
}

/// The host verifies the bearer token and passes the scopes it agreed to
/// as a ceiling. A grant must always have this restriction.
impl Accounting {
    pub fn credential_policy(&self, id: &str) -> &supply::CredentialPolicy {
        static DEFAULT: std::sync::LazyLock<supply::CredentialPolicy> =
            std::sync::LazyLock::new(Default::default);
        self.credentials.get(id).unwrap_or(&DEFAULT)
    }

    /// The upstream account of a credential. The administrator's ID is only
    /// unique within a channel.
    pub fn account(&self, channel: &str, credential: &str) -> Option<supply::Subject> {
        let id = self.credential_policy(credential).account.as_ref()?;
        Some(supply::Subject::account(&format!("{channel}/{id}")))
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

/// How much of a budget is used.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "Budget"))]
pub struct Budget {
    pub rule_id: String,
    pub scope: quota::Scope,
    pub measure: ledger::Measure,
    pub maximum: i64,
    pub used: i64,
    pub enforcement: ledger::Enforcement,
    pub window: Window,
    pub resets_at_ms: Option<i64>,
}

impl Accounting {
    /// The budgets that requests of this caller can use up.
    pub async fn budgets(
        &self,
        store: &Store,
        caller: &policy::Caller<'_>,
        at_ms: i64,
    ) -> Result<Vec<Budget>, Error> {
        let mut found = Vec::new();
        let mut limits = Vec::new();
        for id in caller.limits() {
            let Some(constraint) = self.constraints.get(id) else {
                continue;
            };
            let Kind::Budget {
                measure,
                maximum,
                enforcement,
                window,
            } = &constraint.kind
            else {
                continue;
            };
            let subject = constraint.scope.subject(caller.identity(), "", "", None);
            let (Some(subject), Some(period)) = (subject, window.resolve(at_ms)) else {
                continue;
            };
            limits.push(ledger::Limit {
                rule_id: id.to_owned(),
                subject: serde_json::to_string(&subject)?,
                measure: measure.clone(),
                period,
                maximum: *maximum,
                enforcement: *enforcement,
                amount: 0,
            });
            found.push((constraint.scope, *window));
        }
        let balances = store.quotas(&limits, at_ms).await?;
        Ok(balances
            .into_iter()
            .zip(found)
            .map(|(balance, (scope, window))| Budget {
                rule_id: balance.limit.rule_id.clone(),
                scope,
                measure: balance.limit.measure.clone(),
                maximum: balance.limit.maximum,
                used: balance.used,
                enforcement: balance.limit.enforcement,
                window,
                resets_at_ms: balance.resets_at_ms,
            })
            .collect())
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
    pub supply: &'a supply::Supply,
}

/// The request of a caller, from its first dispatch to its last.
pub struct Call {
    pub id: String,
    identity: Identity,
    product: Option<String>,
    operation: String,
}

/// Only the first dispatch counts as a request of the caller. Internal retries
/// and conversion steps carry the original call ID.
pub enum Work<'a> {
    First { id: &'a str },
    Continue(&'a Call),
}

pub struct Prepared {
    pub call: Option<Call>,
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
    pub call: Option<(Call, limits::Admission)>,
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

    /// Acquire short-lived permits before the durable record. Nothing may be
    /// sent unless both have succeeded.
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
        let failure = match store.admit(&self.attempt).await {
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
    /// Of the price. None if the dispatch costs nothing.
    currency: Option<&'a str>,
    first: bool,
}

impl Accounting {
    fn limits<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
        route: &Route<'_>,
        at: i64,
        flow: &mut Vec<limits::Limit>,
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
                    if let ledger::Measure::Money(unit) = measure {
                        match route.currency {
                            None => continue,
                            Some(currency) if currency == unit => (),
                            Some(_) if *enforcement == ledger::Enforcement::Notify => (),
                            Some(_) => return Err(invalid()),
                        }
                    }
                    let requests = ledger::Measure::Quantity(Metric::Requests);
                    if !route.first && !constraint.scope.supply() && *measure == requests {
                        continue;
                    }
                    budgets.push(ledger::Limit {
                        rule_id: id.to_owned(),
                        subject: serde_json::to_string(&subject)?,
                        measure: measure.clone(),
                        period: window.resolve(at).ok_or_else(invalid)?,
                        maximum: *maximum,
                        enforcement: *enforcement,
                        // The one part that is known in advance.
                        amount: i64::from(*measure == requests),
                    });
                }
            }
        }
        Ok(budgets)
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
        let account = self.account(channel, credential);
        let account = account.as_ref().map(supply::Subject::as_str);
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
            Work::First { id } => {
                let call = Call {
                    id: id.into(),
                    identity: identity.clone(),
                    product: product.map(str::to_owned),
                    operation: operation.into(),
                };
                (call.id.clone(), Some(call))
            }
        };
        // A conversion can dispatch a different operation. Apply that
        // operation's authorization, price and supply limits.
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
        let terms = dispatch_rules.dispatch(&candidate, credential);
        let currency = match &terms.price {
            Some(price) => self
                .prices
                .currency(price.tariff, target.model.as_deref(), native)?,
            None => None,
        };
        let route = Route {
            caller: identity,
            provider: &target.provider,
            credential,
            account,
            currency,
            first: call.is_some(),
        };
        let mut call_flow = Vec::new();
        let mut attempt_flow = Vec::new();
        let own = rules
            .limits()
            .into_iter()
            .chain(rules.target_limits(&candidate));
        let mut limits = self.limits(own, &route, at_ms, &mut call_flow)?;
        limits.extend(self.limits(terms.limits, &route, at_ms, &mut attempt_flow)?);
        if call.is_none() {
            call_flow.clear();
        }
        let attempt = ledger::Attempt {
            id: id.into(),
            call_id: Some(call_id),
            identity: Some(identity.clone()),
            parent_id: parent.map(str::to_owned),
            purpose: purpose.into(),
            provider: target.provider.clone(),
            credential_id: credential.into(),
            account_id: account.map(str::to_owned),
            product: product.map(str::to_owned),
            model: target.model.clone(),
            operation: native.into(),
            quote: terms.price.map(|price| ledger::Quote {
                rule_id: price.rule.into(),
                tariff: price.tariff.clone(),
            }),
            dispatched_at_ms: at_ms,
            claim: None,
            limits,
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

/// Only a definitive refusal or other proof of zero usage is Unconsumed.
pub enum CostEvidence {
    Metered,
    Unconsumed,
}

/// The cumulative usage of an attempt. The record has the ID of the attempt. A
/// correction has a higher version.
pub struct Observation<'a> {
    pub record: &'a store::UsageRecord,
    pub version: i64,
    pub outcome: ledger::Outcome,
    pub cost: CostEvidence,
}

impl Accounting {
    /// Commit the usage together with its cost at the price in force now, and
    /// the movements of the limits.
    pub async fn settle(
        &self,
        store: &Store,
        attempt: &ledger::Attempt,
        observation: Observation<'_>,
        now_ms: i64,
    ) -> Result<(), Error> {
        // A failure that reported no usage costs nothing.
        let failed = matches!(
            observation.outcome,
            ledger::Outcome::Failed | ledger::Outcome::Cancelled
        );
        let mut record = Cow::Borrowed(observation.record);
        let consumed = match observation.cost {
            CostEvidence::Metered => !(failed && record.usage.quantities.is_empty()),
            CostEvidence::Unconsumed => {
                if !record.usage.quantities.is_empty() {
                    record.to_mut().usage.quantities.clear();
                }
                false
            }
        };
        let settlement = match self.settlement(attempt, &observation, consumed) {
            Err(error) => {
                store
                    .mark_unknown(&attempt.id, &error.to_string(), now_ms)
                    .await?;
                return Err(error.into());
            }
            Ok(settlement) => settlement,
        };
        store
            .settle(&settlement, &record, now_ms)
            .await?
            .then_some(())
            .ok_or(Error::Missing)
    }

    fn settlement(
        &self,
        attempt: &ledger::Attempt,
        observation: &Observation<'_>,
        consumed: bool,
    ) -> Result<ledger::Settlement, pricing::Error> {
        use pricing::{Source, Status};
        let usage = &observation.record.usage;
        let mut settlement = ledger::Settlement {
            version: observation.version,
            complete: true,
            outcome: observation.outcome,
            charge: Some(ledger::Charge::Free),
        };
        if consumed {
            let measured = usage.completeness == crate::metering::Completeness::Complete;
            let counted = attempt.limits.iter().any(|limit| {
                matches!(&limit.measure, ledger::Measure::Quantity(m) if *m != Metric::Requests)
            });
            (settlement.charge, settlement.complete) = match &attempt.quote {
                None => (None, measured),
                Some(quote) => {
                    let price = self.prices.charge(
                        &quote.tariff,
                        attempt.model.as_deref(),
                        &attempt.operation,
                        usage,
                    )?;
                    let basis = match price.source {
                        Source::Subscription => ledger::Basis::Estimated,
                        Source::Contract => ledger::Basis::Contract,
                    };
                    let charge = match price.amount {
                        _ if price.status == Status::Free => Some(ledger::Charge::Free),
                        amount => amount.map(|amount| ledger::Charge::Amount {
                            currency: amount.currency,
                            nanos: amount.nanos,
                            basis,
                        }),
                    };
                    let priced = !matches!(price.status, Status::Unknown | Status::Partial);
                    (charge, priced && (measured || !counted))
                }
            };
        }
        Ok(settlement)
    }
}
