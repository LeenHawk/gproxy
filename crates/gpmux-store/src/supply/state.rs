use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ptr,
};

/// A whole allowance, in millionths.
pub const FULL: u32 = 1_000_000;
const HEARTBEAT_MS: i64 = 300_000;
const THROTTLE_MS: i64 = 30_000;
const CHECK_DELAY_MS: i64 = 30_000;
/// Failures count per credential, operation and upstream model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FailureCooldown {
    pub threshold: std::num::NonZeroU16,
    pub step_secs: u32,
    pub maximum_secs: u32,
}

impl Default for FailureCooldown {
    fn default() -> Self {
        Self {
            threshold: std::num::NonZeroU16::new(3).unwrap(),
            step_secs: 30,
            maximum_secs: 600,
        }
    }
}

/// Who a limit belongs to upstream.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Subject(pub(super) String);

impl Subject {
    pub fn credential(id: &str) -> Self {
        Self(format!("credential:{id}"))
    }

    /// An account or project shared by credentials. The ID has to be unique
    /// across vendors, such as `codex/acct_1`, and come from a trusted channel
    /// or an administrator.
    pub fn account(id: &str) -> Self {
        Self(format!("account:{id}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn credential_id(&self) -> Option<&str> {
        self.0.strip_prefix("credential:")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ReadingKind"))]
pub enum Kind {
    /// A subscription window, credits or a balance.
    Allowance,
    /// A short-term rate limit. It never implies that an allowance is used up.
    Rate,
}

impl Kind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Allowance => "allowance",
            Self::Rate => "rate",
        }
    }
}

/// Quantities are in millionths of `unit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Level {
    Unknown,
    /// The used share in millionths, up to [`FULL`].
    Used(u32),
    Quota {
        unit: String,
        remaining: i64,
        limit: i64,
    },
    Balance {
        unit: String,
        remaining: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LimitEnd"))]
pub enum End {
    /// The allowance is replenished.
    Resets(i64),
    /// What remains is lost.
    Expires(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ReadingSource"))]
pub enum Source {
    Headers,
    Query,
    /// The provider refused a request because of this limit.
    Refusal,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ModelScope"))]
pub enum Models {
    #[default]
    All,
    Only(Vec<String>),
    Except(Vec<String>),
    /// `claude-sonnet` covers `claude-sonnet-5` but not `claude-sonnets`.
    Families(Vec<String>),
}

impl Models {
    pub(super) fn cover(&self, model: Option<&str>) -> bool {
        let listed = |models: &[String]| model.is_some_and(|m| models.iter().any(|x| x == m));
        match self {
            Self::All => true,
            Self::Only(models) => listed(models),
            Self::Except(models) => !listed(models),
            Self::Families(families) => model.is_some_and(|model| {
                families.iter().any(|family| {
                    model
                        .strip_prefix(family.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '/', '@']))
                })
            }),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LimitScope"))]
pub struct Scope {
    pub models: Models,
    /// None covers every operation.
    pub operations: Option<Vec<String>>,
}

impl Scope {
    fn covers(&self, target: &Target<'_>) -> bool {
        self.models.cover(target.model)
            && self
                .operations
                .as_ref()
                .is_none_or(|operations| operations.iter().any(|x| x == target.operation))
    }
}

/// One limit as reported by the provider. Limits with separate allowances,
/// such as the weekly windows of two model families, need separate dimensions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Reading {
    pub kind: Kind,
    pub dimension: String,
    pub scope: Scope,
    pub window_secs: Option<u64>,
    pub level: Level,
    /// The provider's own verdict. None derives it from `level`.
    pub exhausted: Option<bool>,
    pub end: Option<End>,
    /// The channel confirms that paid balance can extend this limit.
    pub overage: bool,
    pub source: Source,
    /// When the exchange behind the reading was sent and answered.
    pub sent_at_ms: i64,
    pub received_at_ms: i64,
}

impl Reading {
    pub fn exhausted(&self) -> Option<bool> {
        self.exhausted.or(match self.level {
            Level::Unknown => None,
            Level::Used(used) => Some(used >= FULL),
            Level::Quota { remaining, .. } | Level::Balance { remaining, .. } => {
                Some(remaining <= 0)
            }
        })
    }

    pub fn resets_at_ms(&self) -> Option<i64> {
        match (self.end, self.kind) {
            (Some(End::Resets(at)), _) => Some(at),
            (_, Kind::Rate) => Some(self.received_at_ms + THROTTLE_MS),
            _ => None,
        }
    }

    /// In millionths. None for a balance or an unknown level.
    pub fn used_share(&self) -> Option<u32> {
        if self.exhausted() == Some(true) {
            return Some(FULL);
        }
        match self.level {
            Level::Used(used) => Some(used.min(FULL)),
            Level::Quota {
                remaining, limit, ..
            } if limit > 0 => {
                let used = i128::from(limit) - i128::from(remaining);
                let share = used * i128::from(FULL) / i128::from(limit);
                Some(share.clamp(0, i128::from(FULL)) as u32)
            }
            _ => None,
        }
    }

    /// In millionths of `unit`. None if the provider reports another unit.
    pub fn remaining(&self, unit: &str) -> Option<u64> {
        match &self.level {
            Level::Quota {
                unit: reported,
                remaining,
                ..
            }
            | Level::Balance {
                unit: reported,
                remaining,
            } if reported == unit => Some(if self.exhausted() == Some(true) {
                0
            } else {
                u64::try_from(*remaining).unwrap_or(0)
            }),
            _ => None,
        }
    }

    /// Whether the reading says nothing about `now_ms` anymore.
    pub fn outdated(&self, now_ms: i64) -> bool {
        match self.end {
            Some(End::Expires(at)) if self.kind == Kind::Allowance => {
                at <= now_ms && self.exhausted() != Some(true)
            }
            _ => self.resets_at_ms().is_some_and(|at| at <= now_ms),
        }
    }

    fn payable(&self) -> bool {
        self.overage && self.source != Source::Refusal
    }

    fn severity(&self) -> u8 {
        match self.exhausted() {
            Some(true) if self.payable() => 1,
            Some(true) => 2,
            _ => 0,
        }
    }

    fn differs(&self, next: &Self) -> bool {
        let percent = |reading: &Self| reading.used_share().map(|used| used / (FULL / 100));
        let moved = match (self.resets_at_ms(), next.resets_at_ms()) {
            (Some(a), Some(b)) => a.abs_diff(b) > HEARTBEAT_MS as u64,
            (a, b) => a != b,
        };
        self.severity() != next.severity()
            || self.kind == Kind::Allowance
                && (moved || self.scope != next.scope || percent(self) != percent(next))
    }

    /// Why the limit keeps requests in its scope off the credential.
    pub fn block(&self, policy: &CredentialPolicy, now_ms: i64) -> Option<LimitBlock> {
        if self.outdated(now_ms) {
            return None;
        }
        let exhausted = self.exhausted() == Some(true);
        let reason = match self.kind {
            Kind::Rate if exhausted => BlockReason::Limited,
            Kind::Rate => return None,
            Kind::Allowance if exhausted && !(policy.allow_paid_usage && self.payable()) => {
                BlockReason::Exhausted
            }
            Kind::Allowance => {
                let ceiling = *policy.max_used.get(&self.dimension)?;
                if self.used_share()? < ceiling {
                    return None;
                }
                BlockReason::Ceiling
            }
        };
        Some(LimitBlock {
            reason,
            until_ms: self.resets_at_ms(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LimitBlockReason"))]
pub enum BlockReason {
    /// Used up, and paid usage is not allowed or not available.
    Exhausted,
    /// The operator's own ceiling is reached.
    Ceiling,
    /// A short-term rate limit.
    Limited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LimitBlock {
    pub reason: BlockReason,
    /// None if only a later reading or an operator can lift it.
    pub until_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Merged {
    Ignored,
    Updated,
    /// Worth a history entry and a reload in other instances.
    Notable,
}

/// The current reading of one limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub reading: Reading,
    /// Concurrent exchanges disagreed. The stricter reading is kept until a
    /// later one settles it.
    pub conflict: bool,
    /// When to query the provider.
    pub check_at_ms: Option<i64>,
    pub(super) check_delay_ms: i64,
    pub(super) recorded_at_ms: i64,
}

impl State {
    pub fn new(reading: Reading) -> Self {
        let mut state = Self {
            recorded_at_ms: reading.received_at_ms,
            conflict: false,
            check_at_ms: None,
            check_delay_ms: CHECK_DELAY_MS,
            reading,
        };
        state.schedule();
        state
    }

    pub fn merge(&mut self, next: &Reading) -> Merged {
        let current = &self.reading;
        let later = next.sent_at_ms > current.received_at_ms;
        let earlier = next.received_at_ms < current.sent_at_ms;
        let mut disputed = false;
        let replace = match (current.exhausted(), next.exhausted()) {
            (None, Some(_)) => true,
            (Some(_), None) => later && current.outdated(next.sent_at_ms),
            _ if later || earlier => later,
            _ => {
                let (old, new) = (current.severity(), next.severity());
                disputed = old != new && current.kind == Kind::Allowance;
                (new, next.received_at_ms) > (old, current.received_at_ms)
            }
        };
        let raised = disputed && !self.conflict;
        if !replace && !raised {
            return Merged::Ignored;
        }
        let notable = raised
            || current.differs(next)
            || next.received_at_ms - self.recorded_at_ms >= HEARTBEAT_MS;
        self.conflict = disputed || self.conflict && !later;
        if replace {
            self.reading = next.clone();
        }
        if raised {
            self.check_at_ms = None;
        }
        self.schedule();
        if !notable {
            return Merged::Updated;
        }
        self.recorded_at_ms = self.recorded_at_ms.max(next.received_at_ms);
        Merged::Notable
    }

    fn schedule(&mut self) {
        let reading = &self.reading;
        let stuck = reading.kind == Kind::Allowance
            && reading.exhausted() == Some(true)
            && (reading.resets_at_ms().is_none() || reading.overage && !reading.payable());
        if !stuck && !self.conflict {
            self.check_at_ms = None;
            self.check_delay_ms = CHECK_DELAY_MS;
        } else if self.check_at_ms.is_none() {
            let delay = if self.conflict { 0 } else { CHECK_DELAY_MS };
            self.check_at_ms = Some(reading.received_at_ms + delay);
        }
    }
}

/// Consecutive failures of one operation and model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub operation: String,
    pub model: Option<String>,
    pub streak: i32,
    pub failed_at_ms: i64,
}

impl Failure {
    pub fn retry_at(&self, policy: &CredentialPolicy) -> Option<i64> {
        let cap = policy.cooldown.unwrap_or_default();
        let secs =
            (i64::from(self.streak) * i64::from(cap.step_secs)).min(i64::from(cap.maximum_secs));
        (self.streak >= i32::from(cap.threshold.get()) && secs > 0)
            .then(|| self.failed_at_ms.saturating_add(secs * 1000))
    }
    fn block(&self, policy: &CredentialPolicy, now_ms: i64) -> Option<Block<'_>> {
        let until_ms = self.retry_at(policy)?;
        (until_ms > now_ms).then_some(Block {
            cause: Cause::Failing(self),
            until_ms: Some(until_ms),
        })
    }
}

/// What the operator decides for one credential.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CredentialPolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub cooldown: Option<FailureCooldown>,
    /// The upstream account behind this credential. Credentials of the same
    /// channel with the same ID share the limits counted per account. None
    /// falls back to the account that the channel reported, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub account: Option<String>,
    pub disabled: bool,
    /// Continue past exhausted limits that the channel reports as extendable.
    /// Ceilings, other limits and refusals still apply.
    pub allow_paid_usage: bool,
    /// Stop at this used share of a dimension, in millionths.
    pub max_used: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target<'a> {
    pub credential_id: &'a str,
    /// The model sent upstream.
    pub model: Option<&'a str>,
    pub operation: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause<'a> {
    Disabled,
    Invalid(&'a str),
    Limit(BlockReason, &'a Reading),
    Failing(&'a Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block<'a> {
    pub cause: Cause<'a>,
    /// None if only a later reading or an operator can lift it.
    pub until_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialState {
    pub subject: Subject,
    pub account: Option<Subject>,
    /// Why the current secret stopped working for good.
    pub invalid: Option<String>,
    pub failures: Vec<Failure>,
}

/// A snapshot for scheduling. Shared accounts are stored once.
#[derive(Debug, Clone, Default)]
pub struct Supply {
    pub credentials: HashMap<String, CredentialState>,
    pub limits: HashMap<Subject, Vec<State>>,
}

impl Supply {
    /// None if the credential does not exist.
    pub fn target<'a>(&'a self, target: Target<'a>) -> Option<TargetSupply<'a>> {
        let credential = self.credentials.get(target.credential_id)?;
        let limits = |subject| self.limits.get(subject).map_or(&[][..], Vec::as_slice);
        Some(TargetSupply {
            target,
            credential,
            own: limits(&credential.subject),
            shared: credential.account.as_ref().map_or(&[], limits),
        })
    }
}

/// The state that applies to one target.
#[derive(Debug, Clone, Copy)]
pub struct TargetSupply<'a> {
    target: Target<'a>,
    credential: &'a CredentialState,
    own: &'a [State],
    shared: &'a [State],
}

impl<'a> TargetSupply<'a> {
    pub fn credential(&self) -> &'a CredentialState {
        self.credential
    }

    pub fn limits(self) -> impl Iterator<Item = &'a State> {
        self.own
            .iter()
            .chain(self.shared)
            .filter(move |state| state.reading.scope.covers(&self.target))
    }

    pub fn failure(&self) -> Option<&'a Failure> {
        self.credential.failures.iter().find(|failure| {
            failure.operation == self.target.operation
                && failure.model.as_deref() == self.target.model
        })
    }

    /// The block that lasts longest, or None if the target may be used.
    pub fn block(&self, policy: &CredentialPolicy, now_ms: i64) -> Option<Block<'a>> {
        let permanent = |cause| Block {
            cause,
            until_ms: None,
        };
        if policy.disabled {
            return Some(permanent(Cause::Disabled));
        }
        if let Some(reason) = &self.credential.invalid {
            return Some(permanent(Cause::Invalid(reason)));
        }
        self.limits()
            .filter_map(|State { reading, .. }| {
                let LimitBlock { reason, until_ms } = reading.block(policy, now_ms)?;
                Some(Block {
                    cause: Cause::Limit(reason, reading),
                    until_ms,
                })
            })
            .chain(
                self.failure()
                    .and_then(|failure| failure.block(policy, now_ms)),
            )
            .max_by_key(|block| block.until_ms.unwrap_or(i64::MAX))
    }

    /// The current reading of one allowance.
    pub fn allowance(&self, dimension: &str, now_ms: i64) -> Option<&'a Reading> {
        self.allowances(now_ms)
            .find(|reading| reading.dimension == dimension)
    }

    /// The allowance with the highest used share, whatever its unit.
    pub fn tightest(&self, now_ms: i64) -> Option<&'a Reading> {
        self.allowances(now_ms)
            .filter(|reading| reading.used_share().is_some())
            .max_by_key(|reading| reading.used_share())
    }

    fn allowances(self, now_ms: i64) -> impl Iterator<Item = &'a Reading> {
        self.limits()
            .map(|state| &state.reading)
            .filter(move |reading| reading.kind == Kind::Allowance && !reading.outdated(now_ms))
    }
}

/// The total of one allowance over several targets, counting a shared account
/// once. None unless every target reports it in `unit`.
pub fn pooled_remaining<'a>(
    targets: impl IntoIterator<Item = TargetSupply<'a>>,
    dimension: &str,
    unit: &str,
    now_ms: i64,
) -> Option<u64> {
    let mut seen = HashSet::new();
    let mut total = 0_u64;
    for target in targets {
        let reading = target.allowance(dimension, now_ms)?;
        let remaining = reading.remaining(unit)?;
        if seen.insert(ptr::from_ref(reading)) {
            total = total.saturating_add(remaining);
        }
    }
    (!seen.is_empty()).then_some(total)
}
