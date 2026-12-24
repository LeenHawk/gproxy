//! Versioned price books, sell and cost plans, and exact charges.
//!
//! The policy layer picks a plan ID. [`Catalog::quote`] locks its versions
//! before dispatch and [`Catalog::charge`] prices the usage afterwards. Both
//! are pure. A unit is always priced from its cumulative usage, and
//! [`Charge::difference`] gives what a later revision adds to the ledger.
mod catalog;
mod charge;
mod exact;
mod meter;

pub use catalog::{CardRef, Catalog, Currency, Edition, Quote, Version};
pub use charge::{
    Charge, Cost, Estimate, Evidence, Fact, FactSource, Issue, Item, Line, Origin, Share, Source,
    Specs, Status,
};
pub use exact::Factor;

use exact::Exact;
use gpmux_metering::Metric;
use serde::{Deserialize, Serialize};
use std::num::{NonZeroU32, NonZeroU64};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("no plan {0} in effect")]
    NoPlan(String),
    #[error("no price book {0} in effect")]
    NoBook(String),
    #[error("price book {book} does not cover {operation} on {model:?}")]
    NoCard {
        book: String,
        model: Option<String>,
        operation: String,
    },
    #[error("quoted version {1} of {0} is not loaded")]
    NoVersion(String, u64),
    #[error("invalid {id} version {version}: {reason}")]
    Invalid {
        id: String,
        version: u64,
        reason: &'static str,
    },
    #[error("expected {expected}, got {actual}")]
    Currency { expected: String, actual: String },
    #[error("the amount does not fit")]
    Overflow,
}

/// `nanos` are billionths of the currency's main unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Money {
    pub currency: String,
    pub nanos: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Rounding {
    Down,
    Up,
    HalfUp,
    HalfEven,
}

/// The total of one unit is rounded once, to a multiple of `quantum` nanos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceSettlement"))]
pub struct Settlement {
    pub quantum: NonZeroU32,
    pub rounding: Rounding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceBook"))]
pub struct Book {
    pub currency: String,
    pub settlement: Settlement,
    /// Amounts value a subscription's use and were not paid per call.
    #[serde(default)]
    pub subscription: bool,
    /// The first card covering the model and operation is used.
    pub cards: Vec<Card>,
}

/// Models are public product IDs in a sell book and native IDs in a cost book.
/// An absent list covers everything, an empty one nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceCard"))]
pub struct Card {
    pub models: Option<Vec<String>>,
    pub operations: Option<Vec<String>>,
    /// The first match for a metric is used, so exceptions come first.
    pub prices: Vec<Price>,
    /// Every match is applied.
    #[serde(default)]
    pub adjustments: Vec<Adjustment>,
    /// Lowest total of a unit, in nanos, after adjustments.
    #[serde(default)]
    pub minimum: i64,
    /// What `min_context` counts.
    #[serde(default = "default_context")]
    pub context: Vec<Metric>,
    #[serde(default)]
    pub mixed_cache: MixedCache,
}

fn default_context() -> Vec<Metric> {
    vec![
        Metric::InputTokens,
        Metric::CacheReadTokens,
        Metric::CacheWriteTokens,
    ]
}

/// Media input counts include cached tokens without saying how many. This
/// decides how a separately priced one is billed when part of a prompt is cached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum MixedCache {
    /// Leave the uncached input unbilled and report it.
    #[default]
    Review,
    /// Bill all uncached input at the input price.
    Total,
}

/// A detail such as reasoning is taken out of its total only if it has a price
/// of its own. An explicit zero is free. A request fee is a price for
/// [`Metric::Requests`], counted once per unit unless the usage has a number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Price {
    pub metric: Metric,
    #[serde(default)]
    pub when: When,
    pub rate: Rate,
    /// The number of units the rate buys, such as 1000000.
    pub per: NonZeroU64,
    /// Quantities are rounded up to a multiple of this.
    #[serde(default)]
    pub increment: Option<NonZeroU64>,
}

/// Prices in nanos. Bands ascend from zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceRate"))]
pub enum Rate {
    Flat(i64),
    /// The last band reached prices the whole quantity.
    Whole(Vec<Band>),
    /// Each band prices only the part above its `from`.
    Graduated(Vec<Band>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceBand"))]
pub struct Band {
    pub from: u64,
    pub nanos: i64,
}

/// All given conditions must hold. An unknown value matches none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceCondition"))]
pub struct When {
    pub service_tiers: Option<Vec<String>>,
    pub sizes: Option<Vec<String>>,
    pub qualities: Option<Vec<String>>,
    pub min_context: Option<u64>,
}

/// Applies to the listed metrics only, or to all without a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceAdjustment"))]
pub struct Adjustment {
    #[serde(default)]
    pub when: When,
    #[serde(default)]
    pub metrics: Option<Vec<Metric>>,
    pub multiplier: Factor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PricePlan"))]
pub enum Plan {
    Free,
    /// Count usage without billing it.
    StatisticsOnly,
    PerRequest(Money),
    Book {
        book: String,
        /// Applied on top of the card's own adjustments.
        #[serde(default)]
        adjustments: Vec<Adjustment>,
        /// Final prices that go before the card's and are never adjusted.
        #[serde(default)]
        overrides: Vec<Price>,
        /// Replaces the card's minimum.
        #[serde(default)]
        minimum: Option<i64>,
    },
    Resale {
        currency: String,
        settlement: Settlement,
        /// The kinds of upstream work passed on. Others are not billed.
        includes: Vec<String>,
        allocation: Allocation,
        multiplier: Factor,
        /// Added once per request, in nanos.
        #[serde(default)]
        request_fee: i64,
    },
}

/// How work shared by several requests is resold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Allocation {
    /// Each request pays the full cost.
    Full,
    /// Each request pays its [`Cost::share`].
    Shared,
}

/// A fixed rate version for budgets that span currencies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExchangeRate {
    pub id: String,
    pub version: u64,
    pub from: String,
    pub to: String,
    /// Nanos of `to` for one main unit of `from`.
    pub nanos: i64,
}

impl ExchangeRate {
    pub fn convert(&self, money: &Money, settlement: Settlement) -> Result<Money> {
        if money.currency != self.from {
            return Err(Error::Currency {
                expected: self.from.clone(),
                actual: money.currency.clone(),
            });
        }
        let nanos = Exact::ratio(money.nanos.unsigned_abs().into(), 1_000_000_000)
            .times(self.nanos.into(), 1)?
            .round(settlement)?;
        Ok(Money {
            currency: self.to.clone(),
            nanos: nanos * money.nanos.signum(),
        })
    }
}
