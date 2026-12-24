use super::{Factor, Money, Quote, Result, Settlement, exact::Exact};
use gpmux_metering::{Metric, Usage};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// What one billing unit used, cumulatively. A sale takes the delivered usage,
/// a cost takes what the upstream call consumed.
#[derive(Debug, Clone, Copy)]
pub struct Evidence<'a> {
    pub usage: &'a Usage,
    /// The tier sold to the caller. It takes precedence over the reported one.
    pub agreed_tier: Option<&'a str>,
    /// Set when the quantities were estimated or simulated.
    pub estimate: Option<&'a Estimate>,
    /// Read by resale plans only.
    pub costs: &'a [Cost<'a>],
}

impl<'a> Evidence<'a> {
    pub fn new(usage: &'a Usage) -> Self {
        Self {
            usage,
            agreed_tier: None,
            estimate: None,
            costs: &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeEstimate"))]
pub struct Estimate {
    pub method: String,
    pub version: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Cost<'a> {
    pub unit: &'a str,
    /// Compared with the plan's `includes`.
    pub kind: &'a str,
    pub charge: &'a Charge,
    pub share: Share,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub weight: u64,
    pub total: NonZeroU64,
}

impl Share {
    pub const WHOLE: Self = Self {
        weight: 1,
        total: NonZeroU64::MIN,
    };
}

/// A priced unit with all that is needed to compute it again: the exact line
/// amounts are summed, rounded by `settlement` and raised to the minimum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Charge {
    pub quote: Option<Quote>,
    pub status: Status,
    pub source: Source,
    /// How the amount, or a cost it resells, was estimated.
    pub estimate: Option<Estimate>,
    /// The sum of the lines, `rounding` and `minimum_top_up`. Absent, never
    /// zero, when nothing is known or nothing is to be billed.
    pub amount: Option<Money>,
    pub lines: Vec<Line>,
    pub settlement: Option<Settlement>,
    pub rounding: i64,
    pub minimum_top_up: i64,
    pub specs: Specs,
    pub issues: Vec<Issue>,
    /// The computed amount that a provider's figure replaced. The lines and
    /// issues explain this one.
    pub calculated: Option<Money>,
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
    Resale,
    Provider,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeLine"))]
pub struct Line {
    pub item: Item,
    /// After rounding up to the price's increment.
    pub quantity: u64,
    pub unit_nanos: i64,
    pub per: NonZeroU64,
    pub multipliers: Vec<Factor>,
    /// `quantity * unit_nanos / per * multipliers`. Fractions of a nano carry
    /// over to the next line.
    pub nanos: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ChargeItem"))]
pub enum Item {
    Metric {
        metric: Metric,
        origin: Origin,
    },
    /// `quantity` over `per` is the share of the cost in `unit_nanos`.
    Cost {
        unit: String,
        kind: String,
    },
}

/// The position of the price in the quoted card or in the plan's overrides.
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
    /// The cost of this unit is unknown or not final.
    CostPending(String),
    CostCurrency(String),
    /// None of the resold work is present.
    CostMissing,
}

/// The values the conditions were matched against.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceSpecs"))]
pub struct Specs {
    pub service_tier: Option<Fact>,
    pub size: Option<Fact>,
    pub quality: Option<Fact>,
    pub context: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceFact"))]
pub struct Fact {
    pub value: String,
    pub source: FactSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceFactSource"))]
pub enum FactSource {
    Agreed,
    Reported,
    /// Only the request is known.
    Requested,
}

impl Charge {
    pub(super) fn new(quote: Option<Quote>, status: Status, source: Source) -> Self {
        Self {
            quote,
            status,
            source,
            estimate: None,
            amount: None,
            lines: Vec::new(),
            settlement: None,
            rounding: 0,
            minimum_top_up: 0,
            specs: Specs::default(),
            issues: Vec::new(),
            calculated: None,
        }
    }

    /// The provider's own figure for a unit. It replaces the computed charge.
    pub fn confirmed(amount: Money, computed: Option<Charge>) -> Self {
        let mut charge =
            computed.unwrap_or_else(|| Self::new(None, Status::Final, Source::Provider));
        charge.status = Status::Final;
        charge.source = Source::Provider;
        charge.estimate = None;
        charge.calculated = charge.amount.replace(amount);
        charge
    }

    /// The ledger entries that turn `previous` into this revision of the same
    /// unit. A changed currency reverses the old amount.
    pub fn difference(&self, previous: Option<&Charge>) -> Vec<Money> {
        let old = previous.and_then(|c| c.amount.as_ref());
        let entry = |money: &Money, nanos| Money {
            currency: money.currency.clone(),
            nanos,
        };
        let mut entries = match (old, &self.amount) {
            (Some(old), Some(new)) if old.currency == new.currency => {
                vec![entry(new, new.nanos - old.nanos)]
            }
            (old, new) => old
                .map(|m| entry(m, -m.nanos))
                .into_iter()
                .chain(new.clone())
                .collect(),
        };
        entries.retain(|m| m.nanos != 0);
        entries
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
        item: Item,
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
            item,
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
        quote: &Quote,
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
        let mut charge = Charge::new(Some(quote.clone()), status, source);
        if status != Status::Unknown {
            let rounded = self.sum.round(settlement)?;
            let nanos = rounded.max(minimum);
            charge.rounding = rounded - self.booked;
            charge.minimum_top_up = nanos - rounded;
            charge.amount = Some(Money {
                currency: currency.to_owned(),
                nanos,
            });
        }
        charge.settlement = Some(settlement);
        charge.lines = self.lines;
        charge.issues = self.issues;
        Ok(charge)
    }
}
