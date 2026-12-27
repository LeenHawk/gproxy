//! Declared quota limits, paid usage and reset credits of vendor accounts.
use super::{Account, Provider, operations};
use crate::Target;
use gproxy_channel::channel::{
    QuotaAllowance, QuotaDimension, QuotaEntry, QuotaHeaderContext, QuotaModel, QuotaReset,
    QuotaResetBehavior, QuotaResetOutcome, QuotaResetRequest, QuotaScope, QuotaSubject,
    QuotaTracking, QuotaValue, QuotaWindow,
};
use gproxy_upstream::CredentialView;
use gyrcora_protocol::Operation;
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

/// Asks a channel which limits its paid balance can extend. Whether a
/// credential may do so is decided by the host.
static PAID: LazyLock<Value> = LazyLock::new(|| json!({"allow_paid_usage":true}));

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Models {
    All,
    Only(Vec<String>),
    Except(Vec<String>),
    Families(Vec<String>),
}

/// Quantities are in millionths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Level {
    Unknown,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Resets(i64),
    Expires(i64),
}

/// One limit that the channel declares for an account, as last reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limit {
    pub dimension: String,
    pub models: Models,
    operations: Option<Vec<gproxy_protocol::Operation>>,
    pub window_secs: Option<u64>,
    pub level: Level,
    pub exhausted: Option<bool>,
    pub end: Option<End>,
    /// Paid balance can extend this limit.
    pub payable: bool,
}

impl Limit {
    pub fn every_operation(&self) -> bool {
        self.operations.is_none()
    }

    pub fn covers(&self, operation: Operation) -> bool {
        self.operations.as_ref().is_none_or(|covered| {
            [false, true].into_iter().any(|stream| {
                operations::key(operation, stream)
                    .is_some_and(|key| covered.contains(&key.operation))
            })
        })
    }
}

/// What the vendor reports, in its own units. Quantities are decimal strings,
/// and None means unreported, never zero.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaSnapshot"))]
pub struct QuotaReport {
    pub observed_at_ms: i64,
    pub entries: Vec<ReportEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaEntry"))]
pub struct ReportEntry {
    pub id: String,
    pub source_id: String,
    pub label: Option<String>,
    pub subject: ReportSubject,
    pub model_scope: ReportModels,
    pub value: ReportValue,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaSubject"))]
pub enum ReportSubject {
    Account,
    Organization,
    Project,
    Key,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaModels"))]
pub enum ReportModels {
    All,
    Models(Vec<String>),
    ExceptModels(Vec<String>),
    ModelPrefixes(Vec<String>),
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaValue"))]
pub enum ReportValue {
    Window(ReportAllowance),
    RateLimit(ReportAllowance),
    Budget(ReportAllowance),
    Balance {
        remaining: Option<String>,
        unit: Option<String>,
    },
    /// How used quota is made up, not a limit of its own.
    Breakdown {
        rows: Vec<ReportRow>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaAllowance"))]
pub struct ReportAllowance {
    pub used: Option<String>,
    pub limit: Option<String>,
    pub remaining: Option<String>,
    /// From 0 to 100.
    pub used_percent: Option<String>,
    pub unlimited: Option<bool>,
    pub unit: Option<String>,
    pub period_start_ms: Option<i64>,
    pub period_end_ms: Option<i64>,
    pub reset_behavior: ReportReset,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaResetBehavior"))]
pub enum ReportReset {
    Periodic,
    Recovering,
    /// The allowance expires at the end of the period and is not replenished.
    Expiring,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaBreakdownRow"))]
pub struct ReportRow {
    pub key: String,
    pub label: Option<String>,
    pub percent: String,
}

pub struct Quota {
    pub report: QuotaReport,
    pub limits: Vec<Limit>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ResetOption {
    pub program: String,
    pub grant_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub label: Option<String>,
    pub available_count: Option<u64>,
    pub expires_at_ms: Option<i64>,
    pub next_available_at_ms: Option<i64>,
    pub usable: bool,
    pub ineligible_reason: Option<String>,
    pub clears: Vec<String>,
    pub scope_labels: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Resets {
    pub available_count: Option<u64>,
    pub expires_at_ms: Option<i64>,
    pub credit_expirations_ms: Vec<Option<i64>>,
    pub options: Vec<ResetOption>,
}

/// Names one listed option. The caller chooses `request_id` once per intended
/// redemption.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct Redeem {
    pub request_id: String,
    pub program: String,
    #[serde(default)]
    pub grant_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ResetOutcome"))]
pub enum Outcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
    Ineligible,
    Unavailable,
    Cooldown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Redeemed {
    pub outcome: Outcome,
    pub reason: Option<String>,
    pub windows_reset: Option<u64>,
    /// None means every window.
    pub clears: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetError {
    Unsupported,
    /// The option is not listed or cannot be used now. Nothing was sent.
    NotOffered,
    /// The credits could not be listed. Nothing was sent.
    Failed,
    /// The reset was sent, but its result is unknown.
    Uncertain,
}

impl Provider {
    pub fn supports_quota(&self) -> bool {
        self.channel.quota_query().is_some()
    }

    /// `models` are the upstream models routed to this provider. They expand
    /// limits that a channel only describes model by model.
    pub async fn quota(
        self: &Arc<Self>,
        account: &Arc<Account>,
        models: &[String],
    ) -> Result<Quota, &'static str> {
        let query = self
            .channel
            .quota_query()
            .ok_or("quota query not supported")?;
        let snapshot = query
            .query(self.context(account, &self.client(account)))
            .await
            .map_err(|_| "quota query failed")?;
        let limits = self.limits(account, &snapshot.entries, models);
        let entries = snapshot.entries.into_iter().map(report).collect();
        Ok(Quota {
            report: QuotaReport {
                observed_at_ms: snapshot.observed_at_ms,
                entries,
            },
            limits,
        })
    }

    /// Read the limits that a response reports in its headers.
    pub fn observe(
        &self,
        account: &Account,
        target: &Target,
        status: StatusCode,
        headers: &HeaderMap,
        models: &[String],
    ) -> Vec<Limit> {
        let (Some(observer), Some(_)) = (self.channel.quota_headers(), self.channel.quota_model())
        else {
            return Vec::new();
        };
        let Some(operation) = operations::key(target.operation, false) else {
            return Vec::new();
        };
        let entries = observer
            .observe(QuotaHeaderContext {
                operation,
                upstream_model: target.model.as_deref().unwrap_or_default(),
                status,
                headers,
            })
            .unwrap_or_default();
        if entries.is_empty() {
            return Vec::new();
        }
        self.limits(account, &entries, models)
    }

    fn limits(&self, account: &Account, entries: &[QuotaEntry], models: &[String]) -> Vec<Limit> {
        let Some(quota) = self.channel.quota_model() else {
            return Vec::new();
        };
        let credential = account.view(&self.id);
        let declared = quota.dimensions(self.view(), credential);
        let paid = CredentialView {
            metadata: &PAID,
            ..credential
        };
        entries
            .iter()
            .filter_map(|entry| {
                let dimension = quota.classify(&declared, entry)?;
                if dimension.tracking != QuotaTracking::Reported {
                    return None;
                }
                let payable = quota.allows_paid_usage(paid, &dimension.id);
                limit(quota, &dimension, entry, payable, models)
            })
            .collect()
    }

    fn resetter(&self) -> Result<&dyn QuotaReset, ResetError> {
        self.channel.quota_reset().ok_or(ResetError::Unsupported)
    }

    pub async fn resets(self: &Arc<Self>, account: &Arc<Account>) -> Result<Resets, ResetError> {
        let credits = self
            .resetter()?
            .credits(self.context(account, &self.client(account)))
            .await
            .map_err(|_| ResetError::Failed)?;
        Ok(Resets {
            available_count: credits.available_count,
            expires_at_ms: credits.expires_at_ms,
            credit_expirations_ms: credits.credit_expirations_ms,
            options: credits
                .options
                .into_iter()
                .map(|option| ResetOption {
                    program: option.program,
                    grant_id: option.grant_id,
                    title: option.title,
                    description: option.description,
                    label: option.label,
                    available_count: option.available_count,
                    expires_at_ms: option.expires_at_ms,
                    next_available_at_ms: option.next_available_at_ms,
                    usable: option.usable,
                    ineligible_reason: option.ineligible_reason,
                    clears: option.clears,
                    scope_labels: option.scope_labels,
                })
                .collect(),
        })
    }

    /// Spends one reset credit. The option must be listed as usable right now.
    pub async fn redeem(
        self: &Arc<Self>,
        account: &Arc<Account>,
        request: &Redeem,
    ) -> Result<Redeemed, ResetError> {
        let offered = self.resets(account).await?.options.iter().any(|option| {
            option.usable
                && option.program == request.program
                && option.grant_id == request.grant_id
        });
        if !offered {
            return Err(ResetError::NotOffered);
        }
        let result = self
            .resetter()?
            .reset(
                self.context(account, &self.client(account)),
                QuotaResetRequest {
                    redeem_request_id: &request.request_id,
                    program: Some(&request.program),
                    grant_id: request.grant_id.as_deref(),
                },
            )
            .await
            .map_err(|_| ResetError::Uncertain)?;
        Ok(Redeemed {
            outcome: match result.outcome {
                QuotaResetOutcome::Reset => Outcome::Reset,
                QuotaResetOutcome::NothingToReset => Outcome::NothingToReset,
                QuotaResetOutcome::NoCredit => Outcome::NoCredit,
                QuotaResetOutcome::AlreadyRedeemed => Outcome::AlreadyRedeemed,
                QuotaResetOutcome::Ineligible => Outcome::Ineligible,
                QuotaResetOutcome::Unavailable => Outcome::Unavailable,
                QuotaResetOutcome::Cooldown => Outcome::Cooldown,
            },
            reason: result.reason,
            windows_reset: result.windows_reset,
            clears: result.clears,
        })
    }
}

fn limit(
    quota: &dyn QuotaModel,
    dimension: &QuotaDimension,
    entry: &QuotaEntry,
    payable: bool,
    models: &[String],
) -> Option<Limit> {
    let (level, exhausted, end) = match &entry.value {
        QuotaValue::Window(value) | QuotaValue::RateLimit(value) | QuotaValue::Budget(value) => {
            reading(value)
        }
        QuotaValue::Balance(value) => match value.remaining {
            Some(remaining) => (
                Level::Balance {
                    unit: value.unit.clone().unwrap_or_default(),
                    remaining: millionths(remaining.mantissa(), remaining.scale()),
                },
                Some(remaining.mantissa() <= 0),
                None,
            ),
            None => (Level::Unknown, None, None),
        },
        QuotaValue::Breakdown(_) => return None,
    };
    let scope = match &dimension.scope {
        QuotaScope::Unknown => &entry.model_scope,
        scope => scope,
    };
    Some(Limit {
        dimension: dimension.id.clone(),
        models: covered(quota, &dimension.id, scope, models),
        operations: dimension.operations.clone(),
        window_secs: match dimension.window {
            QuotaWindow::Rolling { seconds } | QuotaWindow::Fixed { seconds, .. } => {
                u64::try_from(seconds).ok()
            }
            QuotaWindow::CalendarDay => Some(86_400),
            QuotaWindow::CalendarWeek => Some(7 * 86_400),
            QuotaWindow::CalendarMonth | QuotaWindow::Total => None,
        },
        level,
        // The vendor goes on serving past a limit that does not block.
        exhausted: if dimension.blocking {
            exhausted
        } else {
            Some(false)
        },
        end,
        payable,
    })
}

/// Unreported values never count as zero.
fn reading(value: &QuotaAllowance) -> (Level, Option<bool>, Option<End>) {
    let end = value.period_end_ms.map(|at| match value.reset_behavior {
        QuotaResetBehavior::Expiring => End::Expires(at),
        _ => End::Resets(at),
    });
    if value.unlimited == Some(true) {
        return (Level::Unknown, Some(false), end);
    }
    let unit = || value.unit.clone().unwrap_or_default();
    let remaining = value.remaining.or_else(|| Some(value.limit? - value.used?));
    let level = match (value.used_percent, remaining, value.limit) {
        (Some(percent), ..) => {
            let used = millionths(percent.mantissa(), percent.scale()) / 100;
            Level::Used(used.clamp(0, 1_000_000) as u32)
        }
        (None, Some(remaining), Some(limit)) => Level::Quota {
            unit: unit(),
            remaining: millionths(remaining.mantissa(), remaining.scale()),
            limit: millionths(limit.mantissa(), limit.scale()),
        },
        (None, Some(remaining), None) => Level::Balance {
            unit: unit(),
            remaining: millionths(remaining.mantissa(), remaining.scale()),
        },
        (None, None, _) => Level::Unknown,
    };
    let full = matches!(level, Level::Used(1_000_000));
    let exhausted = (level != Level::Unknown)
        .then(|| full || remaining.is_some_and(|remaining| remaining.mantissa() <= 0));
    (level, exhausted, end)
}

/// `mantissa / 10^scale` in millionths.
fn millionths(mantissa: i128, scale: u32) -> i64 {
    let value = mantissa.saturating_mul(1_000_000) / 10_i128.pow(scale);
    value.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

/// Channels exclude separately billed models one at a time, so the exclusion
/// is evaluated for the routed models.
fn covered(
    quota: &dyn QuotaModel,
    dimension: &str,
    scope: &QuotaScope,
    models: &[String],
) -> Models {
    let applies = |model: &String| quota.block_applies_to(dimension, Some(model));
    if models.iter().all(applies) {
        return match scope {
            QuotaScope::All | QuotaScope::Unknown => Models::All,
            QuotaScope::Models(ids) => Models::Only(ids.clone()),
            QuotaScope::ExceptModels(ids) => Models::Except(ids.clone()),
            QuotaScope::ModelPrefixes(ids) => Models::Families(ids.clone()),
        };
    }
    if matches!(scope, QuotaScope::All | QuotaScope::Unknown) {
        return Models::Except(models.iter().filter(|m| !applies(m)).cloned().collect());
    }
    Models::Only(
        models
            .iter()
            .filter(|m| applies(m) && scope.matches(m))
            .cloned()
            .collect(),
    )
}

fn allowance(v: QuotaAllowance) -> ReportAllowance {
    ReportAllowance {
        used: v.used.map(|n| n.to_string()),
        limit: v.limit.map(|n| n.to_string()),
        remaining: v.remaining.map(|n| n.to_string()),
        used_percent: v.used_percent.map(|n| n.to_string()),
        unlimited: v.unlimited,
        unit: v.unit,
        period_start_ms: v.period_start_ms,
        period_end_ms: v.period_end_ms,
        reset_behavior: match v.reset_behavior {
            QuotaResetBehavior::Periodic => ReportReset::Periodic,
            QuotaResetBehavior::Recovering => ReportReset::Recovering,
            QuotaResetBehavior::Expiring => ReportReset::Expiring,
            QuotaResetBehavior::Unknown => ReportReset::Unknown,
        },
    }
}

fn report(entry: QuotaEntry) -> ReportEntry {
    ReportEntry {
        id: entry.id,
        source_id: entry.source_id,
        label: entry.label,
        subject: match entry.subject {
            QuotaSubject::Account => ReportSubject::Account,
            QuotaSubject::Organization => ReportSubject::Organization,
            QuotaSubject::Project => ReportSubject::Project,
            QuotaSubject::Key => ReportSubject::Key,
            QuotaSubject::Unknown => ReportSubject::Unknown,
        },
        model_scope: match entry.model_scope {
            QuotaScope::All => ReportModels::All,
            QuotaScope::Models(ids) => ReportModels::Models(ids),
            QuotaScope::ExceptModels(ids) => ReportModels::ExceptModels(ids),
            QuotaScope::ModelPrefixes(ids) => ReportModels::ModelPrefixes(ids),
            QuotaScope::Unknown => ReportModels::Unknown,
        },
        value: match entry.value {
            QuotaValue::Window(v) => ReportValue::Window(allowance(v)),
            QuotaValue::RateLimit(v) => ReportValue::RateLimit(allowance(v)),
            QuotaValue::Budget(v) => ReportValue::Budget(allowance(v)),
            QuotaValue::Balance(v) => ReportValue::Balance {
                remaining: v.remaining.map(|n| n.to_string()),
                unit: v.unit,
            },
            QuotaValue::Breakdown(rows) => ReportValue::Breakdown {
                rows: rows
                    .into_iter()
                    .map(|row| ReportRow {
                        key: row.key,
                        label: row.label,
                        percent: row.percent.to_string(),
                    })
                    .collect(),
            },
        },
    }
}
