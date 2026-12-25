//! Splits a usage into quantities that do not overlap and prices each once.
use super::{
    Adjustment, Card, Error, Evidence, Factor, MixedCache, Price, Rate, Result, When,
    charge::{Fact, FactSource, Issue, Item, Origin, Specs, Tally},
};
use gpmux_metering::{Metric, Metric::*};
use std::collections::BTreeMap;

/// The total that a detail counter overlaps.
fn parent(metric: &Metric) -> Option<Metric> {
    Some(match metric {
        ImageInputTokens | VideoInputTokens | AudioInputTokens => InputTokens,
        CachedAudioInputTokens => CacheReadTokens,
        ReasoningTokens | ImageOutputTokens | VideoOutputTokens | AudioOutputTokens => OutputTokens,
        CacheWrite5mTokens | CacheWrite30mTokens | CacheWrite1hTokens | CacheWrite12hTokens => {
            CacheWriteTokens
        }
        _ => return None,
    })
}

/// Token and tool counts add up. The rest are other measures of the same
/// result, billed only where the contract lists them.
fn additive(metric: &Metric) -> bool {
    !matches!(
        metric,
        Images
            | Videos
            | AudioCharacters
            | LiveMilliseconds
            | AudioMilliseconds
            | VideoMilliseconds
            | Requests
    )
}

impl Specs {
    pub(super) fn resolve(card: &Card, evidence: &Evidence) -> Self {
        let usage = evidence.usage;
        let fact = |value: &str, source| Fact {
            value: value.to_owned(),
            source,
        };
        let known = |reported: &Option<String>, requested: &Option<String>| {
            let reported = reported.as_deref().map(|v| fact(v, FactSource::Reported));
            reported.or_else(|| requested.as_deref().map(|v| fact(v, FactSource::Requested)))
        };
        Self {
            service_tier: match evidence.agreed_tier {
                Some(tier) => Some(fact(tier, FactSource::Agreed)),
                None => known(&usage.actual_service_tier, &usage.request.service_tier),
            },
            size: known(&usage.actual_size, &usage.request.size),
            quality: known(&usage.actual_quality, &usage.request.quality),
            context: card
                .context
                .iter()
                .filter_map(|m| usage.quantities.get(m))
                .fold(0, |sum, n| sum.saturating_add(*n)),
        }
    }
}

impl When {
    fn matches(&self, specs: &Specs) -> bool {
        let among = |allowed: &Option<Vec<String>>, fact: &Option<Fact>| {
            allowed
                .as_ref()
                .is_none_or(|list| fact.as_ref().is_some_and(|f| list.contains(&f.value)))
        };
        among(&self.service_tiers, &specs.service_tier)
            && among(&self.sizes, &specs.size)
            && among(&self.qualities, &specs.quality)
            && self.min_context.is_none_or(|n| specs.context >= n)
    }
}

pub(super) struct Pricer<'a> {
    pub quantities: &'a BTreeMap<Metric, u64>,
    pub specs: &'a Specs,
    pub card: &'a Card,
    pub overrides: &'a [Price],
    pub adjustments: &'a [Adjustment],
    pub tally: Tally,
}

type Found<'a> = (Origin, &'a Price);

impl<'a> Pricer<'a> {
    pub fn run(mut self) -> Result<Tally> {
        let quantities = self.quantities;
        let itemized = self.prices().any(|p| additive(&p.metric));
        for (metric, &total) in quantities {
            let parent = parent(metric);
            if *metric == Requests || parent.as_ref().is_some_and(|p| quantities.contains_key(p)) {
                continue;
            }
            let price = self
                .find(metric)
                .or_else(|| parent.as_ref().and_then(|p| self.find(p)));
            let Some(rest) = self.details(metric, total)? else {
                continue;
            };
            if let Some(price) = price {
                self.bill(metric, rest, price)?;
                if let Some(parent) = parent {
                    self.tally.issue(Issue::Unmeasured(parent));
                }
            } else if rest > 0 && (itemized && additive(metric) || self.lists(metric)) {
                self.tally.issue(Issue::Unpriced(metric.clone()));
            }
        }
        self.unmeasured();

        let requests = quantities.get(&Requests).copied().unwrap_or(1);
        if let Some(price) = self.find(&Requests) {
            self.bill(&Requests, requests, price)?;
        } else if self.lists(&Requests) {
            self.tally.issue(Issue::Unpriced(Requests));
        }
        Ok(self.tally)
    }

    fn prices(&self) -> impl Iterator<Item = &'a Price> + use<'a> {
        self.overrides.iter().chain(&self.card.prices)
    }

    fn lists(&self, metric: &Metric) -> bool {
        self.prices().any(|p| p.metric == *metric)
    }

    fn find(&self, metric: &Metric) -> Option<Found<'a>> {
        let first = |prices: &'a [Price], origin: fn(usize) -> Origin| {
            let mut prices = prices.iter().enumerate();
            prices
                .find(|(_, p)| p.metric == *metric && p.when.matches(self.specs))
                .map(|(i, p)| (origin(i), p))
        };
        first(self.overrides, Origin::Plan).or_else(|| first(&self.card.prices, Origin::Card))
    }

    /// Bill the details that have their own price. Returns what is left of the
    /// total, or None if it cannot be told.
    fn details(&mut self, metric: &Metric, total: u64) -> Result<Option<u64>> {
        let mut priced: Vec<_> = self
            .quantities
            .iter()
            .filter(|(m, n)| **n > 0 && parent(m).as_ref() == Some(metric))
            .filter_map(|(m, n)| Some((m, *n, self.find(m)?)))
            .collect();
        if priced.is_empty() {
            return Ok(Some(total));
        }
        let cached = |m| self.quantities.get(&m).is_some_and(|n| *n > 0);
        if *metric == InputTokens && (cached(CacheReadTokens) || cached(CacheWriteTokens)) {
            let known = self.quantities.get(&CachedAudioInputTokens);
            match (&mut priced[..], known) {
                // The provider says how much of the audio was cached.
                ([(AudioInputTokens, audio, _)], Some(known)) if !cached(CacheWriteTokens) => {
                    *audio = audio.saturating_sub(*known);
                }
                _ if self.card.mixed_cache == MixedCache::Total => return Ok(Some(total)),
                _ => {
                    self.tally.issue(Issue::MixedCache(metric.clone()));
                    return Ok(None);
                }
            }
        }
        let Some(rest) = priced
            .iter()
            .try_fold(total, |rest, (_, n, _)| rest.checked_sub(*n))
        else {
            self.tally.issue(Issue::Conflict(metric.clone()));
            return Ok(None);
        };
        for (detail, n, price) in priced {
            self.bill(detail, n, price)?;
        }
        Ok(Some(rest))
    }

    /// Input and output come together. Any other absent counter matters only
    /// when there is nothing else to bill.
    fn unmeasured(&mut self) {
        let has = |m| self.quantities.contains_key(m);
        let other = match (has(&InputTokens), has(&OutputTokens)) {
            (true, false) => Some(OutputTokens),
            (false, true) => Some(InputTokens),
            _ => None,
        };
        if let Some(other) = other
            && self.lists(&other)
        {
            self.tally.issue(Issue::Unmeasured(other));
        }
        if self.tally.lines.is_empty() && self.tally.issues.is_empty() {
            for price in self.prices() {
                if price.metric != Requests && !self.quantities.contains_key(&price.metric) {
                    self.tally.issue(Issue::Unmeasured(price.metric.clone()));
                }
            }
        }
    }

    fn bill(&mut self, metric: &Metric, quantity: u64, (origin, price): Found) -> Result<()> {
        let quantity = match price.increment {
            Some(step) => quantity
                .checked_next_multiple_of(step.get())
                .ok_or(Error::Overflow)?,
            None => quantity,
        };
        let multipliers: Vec<Factor> = match origin {
            Origin::Plan(_) => Vec::new(),
            Origin::Card(_) => self
                .card
                .adjustments
                .iter()
                .chain(self.adjustments)
                .filter(|a| a.metrics.as_ref().is_none_or(|m| m.contains(metric)))
                .filter(|a| a.when.matches(self.specs))
                .map(|a| a.multiplier)
                .collect(),
        };
        let mut add = |quantity, nanos| {
            let metric = metric.clone();
            let item = Item::Metric { metric, origin };
            self.tally
                .add(item, quantity, nanos, price.per, multipliers.clone())
        };
        match &price.rate {
            Rate::Flat(nanos) => add(quantity, *nanos),
            Rate::Whole(bands) => {
                let reached = bands.partition_point(|b| b.from <= quantity);
                add(quantity, bands[reached - 1].nanos)
            }
            Rate::Graduated(bands) => {
                for (i, band) in bands.iter().enumerate() {
                    if i > 0 && quantity <= band.from {
                        break;
                    }
                    let end = bands.get(i + 1).map_or(quantity, |b| b.from.min(quantity));
                    add(end - band.from, band.nanos)?;
                }
                Ok(())
            }
        }
    }
}
