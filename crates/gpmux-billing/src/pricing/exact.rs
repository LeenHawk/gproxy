use super::{Error, Result, Rounding, Settlement};
use serde::{Deserialize, Serialize};
use std::{fmt, num::NonZeroU32, str::FromStr};

pub(super) const NANO: Settlement = Settlement {
    quantum: NonZeroU32::MIN,
    rounding: Rounding::Down,
};

/// A multiplier with up to six decimals, serialized as a string such as "0.8".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(type = "string"))]
pub struct Factor(u64);

impl Factor {
    pub(super) const SCALE: u64 = 1_000_000;

    pub const fn from_millionths(n: u64) -> Self {
        Self(n)
    }
    pub const fn millionths(self) -> u64 {
        self.0
    }
}

#[derive(Debug, thiserror::Error)]
#[error("expected a decimal multiplier with at most six decimals")]
pub struct InvalidFactor;

impl FromStr for Factor {
    type Err = InvalidFactor;

    fn from_str(s: &str) -> Result<Self, InvalidFactor> {
        let (whole, decimals) = s.split_once('.').unwrap_or((s, "0"));
        let number = |digits: &str| {
            let valid = digits.bytes().all(|b| b.is_ascii_digit());
            digits.parse::<u64>().ok().filter(|_| valid)
        };
        let scale = 6u32
            .checked_sub(decimals.len() as u32)
            .ok_or(InvalidFactor)?;
        number(whole)
            .and_then(|n| n.checked_mul(Self::SCALE))
            .zip(number(decimals))
            .and_then(|(whole, n)| whole.checked_add(n * 10u64.pow(scale)))
            .map(Self)
            .ok_or(InvalidFactor)
    }
}

impl TryFrom<String> for Factor {
    type Error = InvalidFactor;

    fn try_from(s: String) -> Result<Self, InvalidFactor> {
        s.parse()
    }
}

impl From<Factor> for String {
    fn from(factor: Factor) -> Self {
        factor.to_string()
    }
}

impl fmt::Display for Factor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = format!("{}.{:06}", self.0 / Self::SCALE, self.0 % Self::SCALE);
        f.write_str(s.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// A non-negative reduced fraction.
#[derive(Clone, Copy)]
pub(super) struct Exact {
    num: i128,
    den: i128,
}

impl Exact {
    pub const ZERO: Self = Self { num: 0, den: 1 };

    pub fn ratio(num: i128, den: i128) -> Self {
        let g = gcd(num, den);
        Self {
            num: num / g,
            den: den / g,
        }
    }

    pub fn times(self, num: i128, den: i128) -> Result<Self> {
        let (a, b) = (Self::ratio(self.num, den), Self::ratio(num, self.den));
        Ok(Self {
            num: a.num.checked_mul(b.num).ok_or(Error::Overflow)?,
            den: a.den.checked_mul(b.den).ok_or(Error::Overflow)?,
        })
    }

    pub fn plus(self, other: Self) -> Result<Self> {
        let g = gcd(self.den, other.den);
        let sum = || {
            let left = self.num.checked_mul(other.den / g)?;
            let right = other.num.checked_mul(self.den / g)?;
            let den = self.den.checked_mul(other.den / g)?;
            Some(Self::ratio(left.checked_add(right)?, den))
        };
        sum().ok_or(Error::Overflow)
    }

    pub fn floor(self) -> Result<i64> {
        self.round(NANO)
    }

    pub fn round(self, settlement: Settlement) -> Result<i64> {
        let quantum = i128::from(settlement.quantum.get());
        let den = self.den.checked_mul(quantum).ok_or(Error::Overflow)?;
        let (n, rest) = (self.num / den, self.num % den);
        let up = match settlement.rounding {
            Rounding::Down => false,
            Rounding::Up => rest > 0,
            Rounding::HalfUp => rest >= den - rest,
            Rounding::HalfEven => rest > den - rest || rest == den - rest && n % 2 == 1,
        };
        (n + i128::from(up))
            .checked_mul(quantum)
            .and_then(|n| n.try_into().ok())
            .ok_or(Error::Overflow)
    }
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
