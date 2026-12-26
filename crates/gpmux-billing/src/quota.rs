//! Stable subjects and calendar windows for both budgets and flow control.
use crate::Identity;
use chrono::{Datelike, Days, Months, TimeZone};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "QuotaScope"))]
pub enum Scope {
    /// Everything the rule matches spends from one window.
    Shared,
    Personal,
    Organization,
    Member,
    User,
    Key,
    Provider,
    Credential,
    Account,
}

/// Rule selection determines *when* a limit applies. The subject determines
/// which matching requests spend from the same window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject<'a> {
    Shared,
    Personal(&'a str),
    Organization(&'a str),
    Member(&'a str, &'a str),
    User(&'a str),
    Key(&'a str),
    Provider(&'a str),
    Credential(&'a str, &'a str),
    Account(&'a str),
}

impl Scope {
    /// Whether it counts what an upstream serves instead of what a caller uses.
    pub fn supply(self) -> bool {
        matches!(self, Self::Provider | Self::Credential | Self::Account)
    }

    /// The upstream account is a trusted, namespaced ID shared across credentials.
    pub fn subject<'a>(
        self,
        caller: &'a Identity,
        provider: &'a str,
        credential: &'a str,
        account: Option<&'a str>,
    ) -> Option<Subject<'a>> {
        let org = caller.organization_id.as_deref();
        Some(match self {
            Self::Shared => Subject::Shared,
            Self::Personal if org.is_none() => Subject::Personal(&caller.user_id),
            Self::Personal => return None,
            Self::Organization => Subject::Organization(org?),
            Self::Member => Subject::Member(org?, &caller.user_id),
            Self::User => Subject::User(&caller.user_id),
            Self::Key => Subject::Key(caller.key_id()?),
            Self::Provider => Subject::Provider(provider),
            Self::Credential => Subject::Credential(provider, credential),
            Self::Account => Subject::Account(account?),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CalendarPeriod"))]
pub enum Period {
    Total,
    Fixed {
        anchor_ms: i64,
        duration_ms: NonZeroU64,
    },
    Day(#[cfg_attr(feature = "ts", ts(type = "string"))] Tz),
    Week(#[cfg_attr(feature = "ts", ts(type = "string"))] Tz),
    Month(#[cfg_attr(feature = "ts", ts(type = "string"))] Tz),
}

impl Period {
    /// Use the local date of the event itself, including across DST folds
    /// and gaps. Weeks begin on Monday. A reset changes the rule generation.
    pub fn cycle(self, at_ms: i64) -> Option<Cycle> {
        let zone = match self {
            Self::Total => {
                return Some(Cycle {
                    id: 0,
                    ends_at_ms: None,
                });
            }
            Self::Fixed {
                anchor_ms,
                duration_ms,
            } => {
                let elapsed = i128::from(at_ms) - i128::from(anchor_ms);
                let length = i128::from(duration_ms.get());
                let end = i128::from(at_ms) + length - elapsed.rem_euclid(length);
                return Some(Cycle {
                    id: elapsed.div_euclid(length).try_into().ok()?,
                    ends_at_ms: Some(end.try_into().ok()?),
                });
            }
            Self::Day(tz) | Self::Week(tz) | Self::Month(tz) => tz,
        };
        let date = zone.timestamp_millis_opt(at_ms).single()?.date_naive();
        let day = i64::from(date.num_days_from_ce());
        let (id, next) = match self {
            Self::Month(_) => (
                i64::from(date.year()) * 12 + i64::from(date.month0()),
                date.with_day(1)?.checked_add_months(Months::new(1))?,
            ),
            Self::Week(_) => {
                let offset = date.weekday().num_days_from_monday();
                (
                    day - i64::from(offset),
                    date.checked_add_days(Days::new(u64::from(7 - offset)))?,
                )
            }
            _ => (day, date.succ_opt()?),
        };
        // A local midnight can be skipped. Use the first valid instant
        // on the new date, choosing the earlier occurrence on a fold.
        let midnight = next.and_hms_opt(0, 0, 0)?;
        let end = (0..=1440).find_map(|minute| {
            let local = midnight.checked_add_signed(chrono::TimeDelta::minutes(minute))?;
            zone.from_local_datetime(&local).earliest()
        })?;
        Some(Cycle {
            id,
            ends_at_ms: Some(end.timestamp_millis()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cycle {
    pub id: i64,
    pub ends_at_ms: Option<i64>,
}
