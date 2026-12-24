use super::{
    Allocation, Band, Book, Card, Charge, Error, Evidence, Plan, Price, Rate, Result, Share,
    charge::{Issue, Item, Origin, Source, Specs, Status, Tally},
    exact::NANO,
    meter::Pricer,
};
use gpmux_metering::{Completeness, Metric};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// An immutable version, in effect from `from_ms` until the next version or
/// `until_ms`, exclusive. Later versions take effect later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Edition<T> {
    pub id: String,
    pub version: u64,
    pub from_ms: i64,
    pub until_ms: Option<i64>,
    pub terms: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceVersion"))]
pub struct Version {
    pub id: String,
    pub version: u64,
}

/// The formula fixed at first dispatch. Keep it with the request and keep the
/// versions it names loadable for as long as the request may be settled.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceQuote"))]
pub struct Quote {
    pub plan: Version,
    pub card: Option<CardRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PriceCardRef"))]
pub struct CardRef {
    pub book: Version,
    pub index: usize,
}

#[derive(Debug, Clone)]
struct Editions<T>(Vec<Edition<T>>);

impl<T> Editions<T> {
    fn new(mut all: Vec<Edition<T>>) -> Result<Self> {
        all.sort_by(|a, b| (&a.id, a.version).cmp(&(&b.id, b.version)));
        for pair in all.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let until = a.until_ms.unwrap_or(b.from_ms);
            if a.id == b.id
                && (a.version == b.version || a.from_ms >= b.from_ms || until > b.from_ms)
            {
                return Err(b.invalid("overlaps the previous version"));
            }
        }
        Ok(Self(all))
    }

    fn at(&self, id: &str, at_ms: i64) -> Option<&Edition<T>> {
        let end = self
            .0
            .partition_point(|e| (e.id.as_str(), e.from_ms) <= (id, at_ms));
        self.0[..end]
            .last()
            .filter(|e| e.id == id && e.until_ms.is_none_or(|until| at_ms < until))
    }

    fn get(&self, version: &Version) -> Result<&Edition<T>> {
        let Version { id, version } = version;
        self.0
            .binary_search_by(|e| (&e.id, e.version).cmp(&(id, *version)))
            .map(|i| &self.0[i])
            .map_err(|_| Error::NoVersion(id.clone(), *version))
    }
}

impl<T> Edition<T> {
    fn version(&self) -> Version {
        Version {
            id: self.id.clone(),
            version: self.version,
        }
    }

    fn invalid(&self, reason: &'static str) -> Error {
        Error::Invalid {
            id: self.id.clone(),
            version: self.version,
            reason,
        }
    }
}

/// Published books and plans, including the versions that open quotes name.
#[derive(Debug, Clone)]
pub struct Catalog {
    books: Editions<Book>,
    plans: Editions<Plan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Currency<'a> {
    Unit(&'a str),
    Free,
    Unpriced,
}

impl Catalog {
    pub fn currency(&self, quote: &Quote) -> Result<Currency<'_>> {
        Ok(match &self.plans.get(&quote.plan)?.terms {
            Plan::Free => Currency::Free,
            Plan::StatisticsOnly => Currency::Unpriced,
            Plan::Book { .. } => Currency::Unit(&self.card(quote)?.0.currency),
            Plan::PerRequest(money) => Currency::Unit(&money.currency),
            Plan::Resale { currency, .. } => Currency::Unit(currency),
        })
    }

    pub fn new(books: Vec<Edition<Book>>, plans: Vec<Edition<Plan>>) -> Result<Self> {
        for book in &books {
            for card in &book.terms.cards {
                check(card.minimum >= 0, &card.prices).map_err(|r| book.invalid(r))?;
            }
        }
        for plan in &plans {
            let valid = match &plan.terms {
                Plan::Free | Plan::StatisticsOnly => Ok(()),
                Plan::PerRequest(money) => check(money.nanos >= 0, &[]),
                Plan::Resale { request_fee, .. } => check(*request_fee >= 0, &[]),
                Plan::Book {
                    book,
                    overrides,
                    minimum,
                    ..
                } if books.iter().any(|b| b.id == *book) => {
                    check(minimum.is_none_or(|n| n >= 0), overrides)
                }
                Plan::Book { .. } => Err("the price book does not exist"),
            };
            valid.map_err(|r| plan.invalid(r))?;
        }
        Ok(Self {
            books: Editions::new(books)?,
            plans: Editions::new(plans)?,
        })
    }

    /// Fails if the plan has no price for the target. Check before dispatch.
    pub fn quote(
        &self,
        plan: &str,
        model: Option<&str>,
        operation: &str,
        at_ms: i64,
    ) -> Result<Quote> {
        let plan = self
            .plans
            .at(plan, at_ms)
            .ok_or_else(|| Error::NoPlan(plan.to_owned()))?;
        let card = match &plan.terms {
            Plan::Book { book, .. } => {
                let book = self
                    .books
                    .at(book, at_ms)
                    .ok_or_else(|| Error::NoBook(book.clone()))?;
                let index = book
                    .terms
                    .cards
                    .iter()
                    .position(|c| c.covers(model, operation))
                    .ok_or_else(|| Error::NoCard {
                        book: book.id.clone(),
                        model: model.map(str::to_owned),
                        operation: operation.to_owned(),
                    })?;
                Some(CardRef {
                    book: book.version(),
                    index,
                })
            }
            _ => None,
        };
        Ok(Quote {
            plan: plan.version(),
            card,
        })
    }

    /// Price a simulated call without dispatching it.
    pub fn trial(
        &self,
        plan: &str,
        model: Option<&str>,
        operation: &str,
        at_ms: i64,
        evidence: &Evidence,
    ) -> Result<Charge> {
        self.charge(&self.quote(plan, model, operation, at_ms)?, evidence)
    }

    /// The same quote and evidence always give the same charge.
    pub fn charge(&self, quote: &Quote, evidence: &Evidence) -> Result<Charge> {
        let plan = &self.plans.get(&quote.plan)?.terms;
        let unbilled = |status| Charge::new(Some(quote.clone()), status, Source::Contract);
        let mut estimate = evidence.estimate;
        let mut charge = match plan {
            Plan::Free => unbilled(Status::Free),
            Plan::StatisticsOnly => unbilled(Status::StatisticsOnly),
            Plan::PerRequest(price) => {
                let mut tally = Tally::new();
                request_fee(&mut tally, evidence, price.nanos)?;
                tally.finish(quote, Source::Contract, &price.currency, NANO, 0, true)?
            }
            Plan::Book {
                adjustments,
                overrides,
                minimum,
                ..
            } => {
                let (book, card) = self.card(quote)?;
                let specs = Specs::resolve(card, evidence);
                let tally = Pricer {
                    quantities: &evidence.usage.quantities,
                    specs: &specs,
                    card,
                    overrides,
                    adjustments,
                    tally: Tally::new(),
                }
                .run()?;
                let measured = evidence.usage.completeness == Completeness::Complete
                    || overrides
                        .iter()
                        .chain(&card.prices)
                        .all(|p| p.metric == Metric::Requests);
                let source = match book.subscription {
                    true => Source::Subscription,
                    false => Source::Contract,
                };
                let minimum = minimum.unwrap_or(card.minimum);
                let (currency, settlement) = (&book.currency, book.settlement);
                Charge {
                    specs,
                    ..tally.finish(quote, source, currency, settlement, minimum, measured)?
                }
            }
            Plan::Resale {
                currency,
                settlement,
                includes,
                allocation,
                multiplier,
                request_fee: fee,
            } => {
                let mut tally = Tally::new();
                let mut costs = evidence
                    .costs
                    .iter()
                    .filter(|c| includes.iter().any(|kind| kind == c.kind))
                    .peekable();
                if costs.peek().is_none() {
                    tally.issue(Issue::CostMissing);
                }
                for cost in costs {
                    estimate = estimate.or(cost.charge.estimate.as_ref());
                    let unit = || cost.unit.to_owned();
                    let nanos = match (&cost.charge.amount, cost.charge.status) {
                        (Some(money), _) if money.currency != *currency => {
                            tally.issue(Issue::CostCurrency(unit()));
                            continue;
                        }
                        (Some(money), Status::Final) => money.nanos,
                        (Some(money), _) => {
                            tally.issue(Issue::CostPending(unit()));
                            money.nanos
                        }
                        (None, Status::Free) => 0,
                        (None, _) => {
                            tally.issue(Issue::CostPending(unit()));
                            continue;
                        }
                    };
                    let share = match allocation {
                        Allocation::Full => Share::WHOLE,
                        Allocation::Shared => cost.share,
                    };
                    let item = Item::Cost {
                        unit: unit(),
                        kind: cost.kind.to_owned(),
                    };
                    tally.add(item, share.weight, nanos, share.total, vec![*multiplier])?;
                }
                if *fee > 0 {
                    request_fee(&mut tally, evidence, *fee)?;
                }
                tally.finish(quote, Source::Resale, currency, *settlement, 0, true)?
            }
        };
        charge.estimate = estimate.cloned();
        Ok(charge)
    }

    fn card(&self, quote: &Quote) -> Result<(&Book, &Card)> {
        let missing = |v: &Version| Error::NoVersion(v.id.clone(), v.version);
        let card = quote.card.as_ref().ok_or_else(|| missing(&quote.plan))?;
        let book = &self.books.get(&card.book)?.terms;
        let found = book.cards.get(card.index);
        Ok((book, found.ok_or_else(|| missing(&card.book))?))
    }
}

impl Card {
    fn covers(&self, model: Option<&str>, operation: &str) -> bool {
        let among = |allowed: &Option<Vec<String>>, value: Option<&str>| {
            allowed
                .as_ref()
                .is_none_or(|list| list.iter().any(|v| Some(v.as_str()) == value))
        };
        among(&self.models, model) && among(&self.operations, Some(operation))
    }
}

fn request_fee(tally: &mut Tally, evidence: &Evidence, nanos: i64) -> Result<()> {
    let requests = evidence.usage.quantities.get(&Metric::Requests);
    let item = Item::Metric {
        metric: Metric::Requests,
        origin: Origin::Plan(0),
    };
    let quantity = requests.copied().unwrap_or(1);
    tally.add(item, quantity, nanos, NonZeroU64::MIN, Vec::new())
}

fn check(amount_valid: bool, prices: &[Price]) -> Result<(), &'static str> {
    let bands_valid = |bands: &[Band]| {
        bands.first().is_some_and(|b| b.from == 0)
            && bands.is_sorted_by(|a, b| a.from < b.from)
            && bands.iter().all(|b| b.nanos >= 0)
    };
    let valid = prices.iter().all(|p| match &p.rate {
        Rate::Flat(nanos) => *nanos >= 0,
        Rate::Whole(bands) | Rate::Graduated(bands) => bands_valid(bands),
    });
    match (amount_valid, valid) {
        (true, true) => Ok(()),
        (false, _) => Err("negative amount"),
        _ => Err("prices must not be negative and bands must ascend from zero"),
    }
}
