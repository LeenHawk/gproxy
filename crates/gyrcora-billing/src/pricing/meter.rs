//! Splits a usage into quantities that do not overlap and prices each once.
use super::{Card, Error, Factor, MixedCache, Price, Rate, Result, When, charge::Tally};
use gyrcora_metering::{Metric, Metric::*, Usage};
use std::collections::BTreeMap;

/// The total that a detail counter overlaps.
fn parent(metric: &Metric) -> Option<Metric> {
    Some(match metric {
        ImageInputTokens | VideoInputTokens | AudioInputTokens => InputTokens,
        CachedAudioInputTokens | CachedImageInputTokens => CacheReadTokens,
        ReasoningTokens | ImageOutputTokens | VideoOutputTokens | AudioOutputTokens => OutputTokens,
        CacheWrite5mTokens | CacheWrite30mTokens | CacheWrite1hTokens | CacheWrite12hTokens => {
            CacheWriteTokens
        }
        _ => return None,
    })
}

/// Token and tool counts add up. The rest are other measures of the same
/// result, billed only where the contract lists them. Tool calls include those
/// with a counter of their own.
fn additive(metric: &Metric) -> bool {
    !matches!(
        metric,
        Images
            | Videos
            | AudioCharacters
            | LiveMilliseconds
            | AudioMilliseconds
            | VideoMilliseconds
            | ToolCalls
            | Requests
    )
}

/// Reported only by answers that used the tool.
fn occasional(metric: &Metric) -> bool {
    matches!(
        metric,
        WebSearches | WebFetches | FileSearches | CodeInterpreterSessions | ToolCalls
    )
}

/// The cached part of a media input.
fn cached_part(metric: &Metric) -> Option<Metric> {
    match metric {
        AudioInputTokens => Some(CachedAudioInputTokens),
        ImageInputTokens => Some(CachedImageInputTokens),
        _ => None,
    }
}

/// The values the conditions of a price are matched against.
pub(super) struct Specs<'a> {
    service_tier: Option<&'a String>,
    size: Option<&'a String>,
    quality: Option<&'a String>,
    context: u64,
}

impl<'a> Specs<'a> {
    pub fn resolve(card: &Card, usage: &'a Usage) -> Self {
        let request = &usage.request;
        Self {
            service_tier: usage
                .actual_service_tier
                .as_ref()
                .or(request.service_tier.as_ref()),
            size: usage.actual_size.as_ref().or(request.size.as_ref()),
            quality: usage.actual_quality.as_ref().or(request.quality.as_ref()),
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
        let among = |allowed: &Option<Vec<String>>, value: Option<&String>| {
            allowed
                .as_ref()
                .is_none_or(|list| value.is_some_and(|value| list.contains(value)))
        };
        among(&self.service_tiers, specs.service_tier)
            && among(&self.sizes, specs.size)
            && among(&self.qualities, specs.quality)
            && self.min_context.is_none_or(|n| specs.context >= n)
    }
}

pub(super) struct Pricer<'a> {
    quantities: &'a BTreeMap<Metric, u64>,
    specs: &'a Specs<'a>,
    card: &'a Card,
    tally: Tally,
}

impl<'a> Pricer<'a> {
    pub fn new(
        quantities: &'a BTreeMap<Metric, u64>,
        specs: &'a Specs<'a>,
        card: &'a Card,
    ) -> Self {
        Self {
            quantities,
            specs,
            card,
            tally: Tally::new(),
        }
    }

    pub fn run(mut self) -> Result<Tally> {
        let quantities = self.quantities;
        let itemized = self.card.prices.iter().any(|p| additive(&p.metric));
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
                // Only a detail was reported, not its total.
                self.tally.open |= parent.is_some();
            } else if rest > 0 && (itemized && additive(metric) || self.lists(metric)) {
                self.tally.open = true;
            }
        }
        self.unmeasured();

        let requests = quantities.get(&Requests).copied().unwrap_or(1);
        if let Some(price) = self.find(&Requests) {
            self.bill(&Requests, requests, price)?;
        } else if self.lists(&Requests) {
            self.tally.open = true;
        }
        Ok(self.tally)
    }

    fn lists(&self, metric: &Metric) -> bool {
        self.card.prices.iter().any(|p| p.metric == *metric)
    }

    fn find(&self, metric: &Metric) -> Option<&'a Price> {
        let mut prices = self.card.prices.iter();
        prices.find(|p| p.metric == *metric && p.when.matches(self.specs))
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
            let mut known = !cached(CacheWriteTokens);
            for (detail, n, _) in &mut priced {
                match cached_part(detail).and_then(|m| self.quantities.get(&m)) {
                    Some(cached) => *n = n.saturating_sub(*cached),
                    None => known = false,
                }
            }
            if !known && self.card.mixed_cache == MixedCache::Review {
                self.tally.open = true;
                return Ok(None);
            }
            if !known {
                let mut rest = total;
                for (_, n, _) in &mut priced {
                    *n = rest.min(*n);
                    rest -= *n;
                }
            }
        }
        let Some(rest) = priced
            .iter()
            .try_fold(total, |rest, (_, n, _)| rest.checked_sub(*n))
        else {
            self.tally.open = true;
            return Ok(None);
        };
        for (detail, n, price) in priced {
            self.bill(detail, n, price)?;
        }
        Ok(Some(rest))
    }

    /// Input and output come together, unless one of them is free. Any other
    /// absent counter matters only when there is nothing else to bill.
    fn unmeasured(&mut self) {
        let has = |m| self.quantities.contains_key(m);
        let other = match (has(&InputTokens), has(&OutputTokens)) {
            (true, false) => Some(OutputTokens),
            (false, true) => Some(InputTokens),
            _ => None,
        };
        if let Some(other) = other {
            let mut prices = self.card.prices.iter();
            self.tally.open |= prices.any(|p| p.metric == other && p.rate != Rate::Flat(0));
        }
        if !self.tally.billed && !self.tally.open {
            let mut prices = self.card.prices.iter();
            self.tally.open = prices.any(|p| {
                p.metric != Requests
                    && !occasional(&p.metric)
                    && !self.quantities.contains_key(&p.metric)
            });
        }
    }

    fn bill(&mut self, metric: &Metric, quantity: u64, price: &'a Price) -> Result<()> {
        let quantity = match price.increment {
            Some(step) => quantity
                .checked_next_multiple_of(step.get())
                .ok_or(Error::Overflow)?,
            None => quantity,
        };
        let multipliers: Vec<Factor> = self
            .card
            .adjustments
            .iter()
            .filter(|a| a.metrics.as_ref().is_none_or(|m| m.contains(metric)))
            .filter(|a| a.when.matches(self.specs))
            .map(|a| a.multiplier)
            .collect();
        let mut add = |quantity, nanos| self.tally.add(quantity, nanos, price.per, &multipliers);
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
