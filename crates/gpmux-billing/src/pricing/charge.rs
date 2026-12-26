use super::{Factor, Money, Result, exact::Exact};
use std::num::NonZeroU64;

/// What an upstream request costs. The exact amounts are summed and rounded once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Charge {
    pub status: Status,
    pub source: Source,
    /// Absent, never zero, when nothing is known or nothing is to be billed.
    pub amount: Option<Money>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Free,
    /// Includes a measured zero.
    Final,
    /// `amount` covers what is proven. The rest awaits usage or review.
    Partial,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Contract,
    Subscription,
}

pub(super) struct Tally {
    sum: Exact,
    pub billed: bool,
    /// Something was used that cannot be billed for sure.
    pub open: bool,
}

impl Tally {
    pub fn new() -> Self {
        Self {
            sum: Exact::ZERO,
            billed: false,
            open: false,
        }
    }

    pub fn add(
        &mut self,
        quantity: u64,
        unit_nanos: i64,
        per: NonZeroU64,
        multipliers: &[Factor],
    ) -> Result<()> {
        let mut amount =
            Exact::ratio(quantity.into(), per.get().into()).times(unit_nanos.into(), 1)?;
        for m in multipliers {
            amount = amount.times(m.millionths().into(), Factor::SCALE.into())?;
        }
        self.sum = self.sum.plus(amount)?;
        self.billed = true;
        Ok(())
    }

    /// `complete` says whether the usage behind the sum is final.
    pub fn finish(self, source: Source, currency: &str, complete: bool) -> Result<Charge> {
        let status = match (complete && !self.open, self.billed) {
            (true, _) => Status::Final,
            (false, true) => Status::Partial,
            (false, false) => Status::Unknown,
        };
        let amount = match status {
            Status::Unknown => None,
            _ => Some(Money {
                currency: currency.to_owned(),
                nanos: self.sum.round()?,
            }),
        };
        Ok(Charge {
            status,
            source,
            amount,
        })
    }
}
