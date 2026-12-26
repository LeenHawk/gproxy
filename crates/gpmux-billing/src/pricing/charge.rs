use super::{Factor, Money, Result, Settlement, exact::Exact};
use gpmux_metering::Metric;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// What an upstream request costs. The exact line amounts are summed, rounded
/// once and raised to the minimum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Charge {
    pub status: Status,
    pub source: Source,
    /// Absent, never zero, when nothing is known or nothing is to be billed.
    pub amount: Option<Money>,
    pub lines: Vec<Line>,
    pub issues: Vec<Issue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeStatus"))]
pub enum Status {
    Free,
    StatisticsOnly,
    /// Includes a measured zero.
    Final,
    /// `amount` covers what is proven. The rest awaits usage or review.
    Partial,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeSource"))]
pub enum Source {
    Contract,
    Subscription,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeLine"))]
pub struct Line {
    pub metric: Metric,
    pub origin: Origin,
    /// After rounding up to the price's increment.
    pub quantity: u64,
    pub unit_nanos: i64,
    pub per: NonZeroU64,
    pub multipliers: Vec<Factor>,
    /// `quantity * unit_nanos / per * multipliers`. Fractions of a nano carry
    /// over to the next line.
    pub nanos: i64,
}

/// The position of the price in the card or in the plan's overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceOrigin"))]
pub enum Origin {
    Card(usize),
    Plan(usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeIssue"))]
pub enum Issue {
    /// Measured, but the contract has no price that applies.
    Unpriced(Metric),
    /// Priced, but not reported.
    Unmeasured(Metric),
    /// Its details add up to more than the total. Neither is billed.
    Conflict(Metric),
    /// A media detail may be partly cached. See [`MixedCache`](super::MixedCache).
    MixedCache(Metric),
}

impl Charge {
    pub(super) fn new(status: Status, source: Source) -> Self {
        Self {
            status,
            source,
            amount: None,
            lines: Vec::new(),
            issues: Vec::new(),
        }
    }
}

pub(super) struct Tally {
    pub lines: Vec<Line>,
    pub issues: Vec<Issue>,
    sum: Exact,
    booked: i64,
}

impl Tally {
    pub fn new() -> Self {
        Self {
            lines: Vec::new(),
            issues: Vec::new(),
            sum: Exact::ZERO,
            booked: 0,
        }
    }

    pub fn issue(&mut self, issue: Issue) {
        if !self.issues.contains(&issue) {
            self.issues.push(issue);
        }
    }

    pub fn add(
        &mut self,
        (metric, origin): (Metric, Origin),
        quantity: u64,
        unit_nanos: i64,
        per: NonZeroU64,
        multipliers: Vec<Factor>,
    ) -> Result<()> {
        let mut amount =
            Exact::ratio(quantity.into(), per.get().into()).times(unit_nanos.into(), 1)?;
        for m in &multipliers {
            amount = amount.times(m.millionths().into(), Factor::SCALE.into())?;
        }
        self.sum = self.sum.plus(amount)?;
        let booked = self.sum.floor()?;
        self.lines.push(Line {
            metric,
            origin,
            quantity,
            unit_nanos,
            per,
            multipliers,
            nanos: booked - self.booked,
        });
        self.booked = booked;
        Ok(())
    }

    /// `complete` says whether the usage behind the lines is final.
    pub fn finish(
        self,
        source: Source,
        currency: &str,
        settlement: Settlement,
        minimum: i64,
        complete: bool,
    ) -> Result<Charge> {
        let status = match (complete && self.issues.is_empty(), self.lines.is_empty()) {
            (true, _) => Status::Final,
            (false, false) => Status::Partial,
            (false, true) => Status::Unknown,
        };
        let mut charge = Charge::new(status, source);
        if status != Status::Unknown {
            let rounded = self.sum.round(settlement)?;
            charge.amount = Some(Money {
                currency: currency.to_owned(),
                nanos: rounded.max(minimum),
            });
        }
        charge.lines = self.lines;
        charge.issues = self.issues;
        Ok(charge)
    }
}
