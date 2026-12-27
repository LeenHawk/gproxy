//! v4 price rules as v5 price books.
//!
//! v4 picks one context tier and one service tier by the prompt size and then
//! derives every token price from both. v5 takes the first matching price of a
//! metric. So every combination is evaluated here and listed, the largest
//! prompt first.
use super::source::{ATOMS, PriceRate, PriceTier};
use gyrcora::{
    billing::pricing::{Price, Rate, When},
    metering::Metric,
};
use serde_json::{Map, Value};
use std::num::NonZeroU64;

const MILLION: u128 = 1_000_000;

/// Token kinds in the order of `PriceTier` prices.
const KINDS: [(&str, usize); 11] = [
    ("input_tokens", 0),
    ("output_tokens", 1),
    ("cached_input_tokens", 0),
    ("reasoning_tokens", 1),
    ("image_input_tokens", 0),
    ("image_output_tokens", 1),
    ("audio_input_tokens", 0),
    ("cached_audio_input_tokens", 2),
    ("audio_output_tokens", 1),
    ("video_input_tokens", 0),
    ("video_tokens", 1),
];
const CACHE_READ: usize = 2;
const CACHE_WRITE: &str = "cache_creation_tokens";

/// Counts that v5 expects a price for as soon as anything beside them has one.
const EXTRAS: [&str; 6] = [
    "tool_use_prompt_tokens",
    "search_units",
    "web_searches",
    "web_fetches",
    "file_searches",
    "code_interpreter_sessions",
];

/// None is a write of unknown retention.
const RETENTIONS: [(Option<u64>, Metric); 5] = [
    (Some(300), Metric::CacheWrite5mTokens),
    (Some(1800), Metric::CacheWrite30mTokens),
    (Some(3600), Metric::CacheWrite1hTokens),
    (Some(43200), Metric::CacheWrite12hTokens),
    (None, Metric::CacheWriteTokens),
];

/// Quantities v5 counts under another name.
pub fn metric(name: &str) -> Metric {
    match name {
        "input_tokens" => Metric::InputTokens,
        "output_tokens" => Metric::OutputTokens,
        "cached_input_tokens" => Metric::CacheReadTokens,
        "reasoning_tokens" => Metric::ReasoningTokens,
        "image_input_tokens" => Metric::ImageInputTokens,
        "image_output_tokens" => Metric::ImageOutputTokens,
        "audio_input_tokens" => Metric::AudioInputTokens,
        "cached_audio_input_tokens" => Metric::CachedAudioInputTokens,
        "audio_output_tokens" => Metric::AudioOutputTokens,
        "video_input_tokens" => Metric::VideoInputTokens,
        "video_tokens" => Metric::VideoOutputTokens,
        "tool_use_prompt_tokens" => Metric::ToolInputTokens,
        "image_outputs" => Metric::Images,
        "video_outputs" => Metric::Videos,
        "audio_seconds" => Metric::AudioMilliseconds,
        "video_seconds" => Metric::VideoMilliseconds,
        "audio_characters" => Metric::AudioCharacters,
        "search_units" => Metric::SearchUnits,
        "web_searches" => Metric::WebSearches,
        "web_fetches" => Metric::WebFetches,
        "file_searches" => Metric::FileSearches,
        "code_interpreter_sessions" => Metric::CodeInterpreterSessions,
        "tool_calls" => Metric::ToolCalls,
        "requests" => Metric::Requests,
        other => Metric::Custom(other.to_owned()),
    }
}

/// How many v5 units one v4 unit has.
pub fn scale(name: &str) -> u64 {
    match name {
        "audio_seconds" | "video_seconds" => 1000,
        _ => 1,
    }
}

/// Exact nanos for one unit.
#[derive(Clone, Copy, PartialEq)]
struct Ratio {
    nanos: u128,
    units: u128,
}

const FREE: Ratio = Ratio { nanos: 0, units: 1 };

impl Ratio {
    fn new(nanos: u128, units: u128) -> Self {
        let (mut a, mut b) = (nanos, units);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Self {
            nanos: nanos / a,
            units: units / a,
        }
    }

    fn per_million(atoms: i64) -> Result<Self, &'static str> {
        let nanos = u128::try_from(atoms).map_err(|_| "a negative price")?;
        Ok(Self::new(nanos, MILLION))
    }

    fn times(self, atoms: i64) -> Result<Self, &'static str> {
        let factor = u128::try_from(atoms).map_err(|_| "a negative multiplier")?;
        let nanos = self.nanos.checked_mul(factor).ok_or(TOO_FINE)?;
        let units = self.units.checked_mul(ATOMS as u128).ok_or(TOO_FINE)?;
        Ok(Self::new(nanos, units))
    }

    /// Per million where that is exact, as price lists are written.
    fn price(self, metric: Metric, when: When) -> Result<Price, &'static str> {
        let (nanos, units) = match MILLION % self.units {
            0 if self.units > 1 => (self.nanos * (MILLION / self.units), MILLION),
            _ => (self.nanos, self.units),
        };
        Ok(Price {
            metric,
            when,
            rate: Rate::Flat(nanos.try_into().map_err(|_| TOO_FINE)?),
            per: u64::try_from(units)
                .ok()
                .and_then(NonZeroU64::new)
                .ok_or(TOO_FINE)?,
            increment: None,
        })
    }
}

const TOO_FINE: &str = "a price that needs more precision than v5 has";

struct Row<'a> {
    metric: &'a str,
    price: Ratio,
    conditions: Option<Map<String, Value>>,
}

impl Row<'_> {
    fn retention(&self) -> Option<Option<u64>> {
        let Some(conditions) = &self.conditions else {
            return Some(None);
        };
        let ttl = conditions.get("ttl_seconds")?;
        let ttl = ttl.as_u64().or_else(|| ttl.as_str()?.parse().ok())?;
        (conditions.len() == 1).then_some(Some(ttl))
    }

    fn when(&self) -> Result<When, &'static str> {
        let mut when = When::default();
        for (name, value) in self.conditions.iter().flatten() {
            let value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let field = match name.as_str() {
                "service_tier" => &mut when.service_tiers,
                "size" => &mut when.sizes,
                "quality" => &mut when.qualities,
                _ => return Err("a condition v5 does not have"),
            };
            *field = Some(vec![value]);
        }
        Ok(when)
    }
}

/// One prompt threshold and service tier.
struct State<'a> {
    context: Option<&'a PriceTier>,
    service: Option<&'a PriceTier>,
    when: When,
}

struct Rule<'a> {
    rows: Vec<Row<'a>>,
    tiers: Vec<&'a PriceTier>,
}

fn service(tier: &PriceTier) -> Option<String> {
    let name = tier.service_tier.as_deref()?.trim();
    (!name.is_empty()).then(|| name.to_lowercase())
}

fn listed(tier: &PriceTier, kind: usize) -> Option<i64> {
    [
        tier.input_per_million,
        tier.output_per_million,
        tier.cache_read_per_million,
        tier.reasoning_per_million,
        tier.image_input_per_million,
        tier.image_output_per_million,
        tier.audio_input_per_million,
        tier.cached_audio_input_per_million,
        tier.audio_output_per_million,
        tier.video_input_per_million,
        tier.video_per_million,
    ][kind]
}

/// The price of a cache write with this retention in one tier.
fn write_price(tier: &PriceTier, ttl: Option<u64>) -> Result<Option<Ratio>, &'static str> {
    let Some(text) = &tier.cache_creation_per_million else {
        return Ok(None);
    };
    let entries: Vec<Value> = serde_json::from_str(text).map_err(|_| "malformed cache prices")?;
    let find = |ttl| {
        entries
            .iter()
            .find(|entry| entry["ttl_seconds"].as_u64() == ttl)
    };
    find(ttl)
        .or_else(|| find(None))
        .map(|entry| decimal(entry["price"].as_str().ok_or("malformed cache prices")?))
        .transpose()
}

/// USD per million as a decimal string.
fn decimal(text: &str) -> Result<Ratio, &'static str> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits: u128 = format!("{whole}{fraction}")
        .parse()
        .map_err(|_| "malformed cache prices")?;
    let nanos = digits.checked_mul(ATOMS as u128).ok_or(TOO_FINE)?;
    let units = 10u128
        .checked_pow(fraction.len() as u32)
        .and_then(|n| n.checked_mul(MILLION))
        .ok_or(TOO_FINE)?;
    Ok(Ratio::new(nanos, units))
}

impl<'a> Rule<'a> {
    fn select(&self, name: Option<&str>, prompt: i64) -> Option<&'a PriceTier> {
        // Tiers are ordered, so the first of equal thresholds is kept.
        let mut found: Option<&PriceTier> = None;
        for tier in &self.tiers {
            if service(tier).as_deref() == name
                && tier.min_prompt_tokens <= prompt
                && found.is_none_or(|f| f.min_prompt_tokens < tier.min_prompt_tokens)
            {
                found = Some(tier);
            }
        }
        found
    }

    fn states(&self) -> Vec<State<'a>> {
        let mut thresholds: Vec<i64> = self.tiers.iter().map(|t| t.min_prompt_tokens).collect();
        thresholds.push(0);
        thresholds.sort_unstable_by(|a, b| b.cmp(a));
        thresholds.dedup();
        let mut services: Vec<String> = self.tiers.iter().filter_map(|t| service(t)).collect();
        services.sort_unstable();
        services.dedup();
        let mut states = Vec::new();
        for prompt in thresholds {
            let context = self.select(None, prompt);
            let min_context = u64::try_from(prompt).ok().filter(|n| *n > 0);
            for name in &services {
                if let Some(tier) = self.select(Some(name), prompt) {
                    states.push(State {
                        context,
                        service: Some(tier),
                        when: When {
                            // v4 ignored the case and v5 does not.
                            service_tiers: Some(vec![name.clone(), name.to_uppercase()]),
                            min_context,
                            ..Default::default()
                        },
                    });
                }
            }
            states.push(State {
                context,
                service: None,
                when: When {
                    min_context,
                    ..Default::default()
                },
            });
        }
        states
    }

    fn token(&self, state: &State, kind: usize) -> Result<Option<Ratio>, &'static str> {
        if let Some(atoms) = state.service.and_then(|tier| listed(tier, kind)) {
            return Ratio::per_million(atoms).map(Some);
        }
        let base = |kind: usize| match state.context.and_then(|tier| listed(tier, kind)) {
            Some(atoms) => Ratio::per_million(atoms).map(Some),
            None => Ok(self
                .rows
                .iter()
                .find(|row| row.metric == KINDS[kind].0)
                .map(|row| row.price)),
        };
        let inherited = match base(kind)? {
            None if kind == CACHE_READ => base(0)?,
            price => price,
        };
        self.multiplied(state, inherited)
    }

    fn write(&self, state: &State, ttl: Option<u64>) -> Result<Option<Ratio>, &'static str> {
        if let Some(tier) = state.service
            && let Some(price) = write_price(tier, ttl)?
        {
            return Ok(Some(price));
        }
        let context = match state.context {
            Some(tier) => write_price(tier, ttl)?,
            None => None,
        };
        let row = |ttl| {
            self.rows
                .iter()
                .find(|row| row.metric == CACHE_WRITE && row.retention() == Some(ttl))
        };
        let base = context.or_else(|| row(ttl).or_else(|| row(None)).map(|row| row.price));
        self.multiplied(state, base)
    }

    fn multiplied(
        &self,
        state: &State,
        base: Option<Ratio>,
    ) -> Result<Option<Ratio>, &'static str> {
        match (base, state.service.and_then(|tier| tier.multiplier)) {
            (Some(price), Some(multiplier)) => price.times(multiplier).map(Some),
            (base, _) => Ok(base),
        }
    }
}

/// The prices of one v4 rule. Fails with a reason when v5 cannot express it.
/// Rates and tiers are in v4's (priority, id) order.
pub fn convert(rates: &[&PriceRate], tiers: &[&PriceTier]) -> Result<Vec<Price>, &'static str> {
    let mut rows = Vec::new();
    for rate in rates {
        let conditions: Option<Map<String, Value>> = match &rate.conditions {
            Some(text) => serde_json::from_str(text).map_err(|_| "malformed conditions")?,
            None => None,
        };
        if rate.unit_quantity <= 0 || conditions.as_ref().is_some_and(Map::is_empty) {
            return Err("a rate that v4 ignored as malformed");
        }
        let value = u128::try_from(rate.value).map_err(|_| "a negative price")?;
        rows.push(Row {
            metric: &rate.metric,
            price: Ratio::new(
                value * ATOMS as u128,
                rate.unit_quantity as u128 * u128::from(scale(&rate.metric)),
            ),
            conditions,
        });
    }
    let token = |row: &Row| KINDS.iter().any(|(name, _)| *name == row.metric);
    if rows
        .iter()
        .any(|row| token(row) && row.conditions.is_some())
    {
        return Err("a conditional token rate");
    }
    let known = |ttl| RETENTIONS.iter().any(|(known, _)| *known == ttl);
    let writes = rows.iter().filter(|row| row.metric == CACHE_WRITE);
    if !writes.map(Row::retention).all(|ttl| ttl.is_some_and(known)) {
        return Err("a cache price with a condition v5 does not have");
    }

    let rule = Rule {
        rows,
        tiers: tiers.to_vec(),
    };
    let states = rule.states();
    let mut prices = Vec::new();

    let mut columns = Vec::new();
    for kind in 0..KINDS.len() {
        let column: Vec<_> = states
            .iter()
            .map(|state| rule.token(state, kind))
            .collect::<Result<_, _>>()?;
        columns.push(column);
    }
    let extra = |row: &Row| EXTRAS.contains(&row.metric);
    let priced = columns.iter().flatten().any(Option::is_some) || rule.rows.iter().any(extra);
    for (kind, (name, parent)) in KINDS.iter().enumerate() {
        // A detail without a price is billed as part of its total. A total
        // without a price was free, which v5 wants to see written down.
        let total = kind <= CACHE_READ;
        if !(total && priced || columns[kind].iter().any(Option::is_some)) {
            continue;
        }
        for (i, state) in states.iter().enumerate() {
            let price = columns[kind][i]
                .or(if total { None } else { columns[*parent][i] })
                .unwrap_or(FREE);
            prices.push(price.price(metric(name), state.when.clone())?);
        }
    }
    let mut writes = Vec::new();
    for (ttl, metric) in RETENTIONS {
        for state in &states {
            let price = rule.write(state, ttl)?;
            writes.push((price, metric.clone(), state.when.clone()));
        }
    }
    if priced || writes.iter().any(|(price, ..)| price.is_some()) {
        for (price, metric, when) in writes {
            prices.push(price.unwrap_or(FREE).price(metric, when)?);
        }
    }

    // Counts follow the first matching condition, then the plain rate.
    let counts = || {
        rule.rows
            .iter()
            .filter(|r| !token(r) && r.metric != CACHE_WRITE)
    };
    for conditional in [true, false] {
        for row in counts().filter(|row| row.conditions.is_some() == conditional) {
            prices.push(row.price.price(metric(row.metric), row.when()?)?);
        }
    }
    for name in EXTRAS {
        if priced && !counts().any(|row| row.metric == name) {
            prices.push(FREE.price(metric(name), When::default())?);
        }
    }
    Ok(prices)
}

/// Prices of what v4 had a name for but never counted.
pub fn new_charges(prices: &[Price]) -> impl Iterator<Item = &'static str> {
    [
        (Metric::FileSearches, "file searches"),
        (Metric::CodeInterpreterSessions, "code interpreter sessions"),
        (Metric::ToolCalls, "tool calls"),
    ]
    .into_iter()
    .filter(|(metric, _)| {
        prices
            .iter()
            .any(|price| price.metric == *metric && price.rate != Rate::Flat(0))
    })
    .map(|(_, name)| name)
}

/// Whether v5 never reports this quantity, so its price has no effect.
pub fn unmeasured(prices: &[Price]) -> impl Iterator<Item = &str> {
    prices.iter().filter_map(|price| match &price.metric {
        Metric::Custom(name) if price.rate != Rate::Flat(0) => Some(name.as_str()),
        _ => None,
    })
}
