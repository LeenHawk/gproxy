use super::{
    Band, Book, Card, Error, Named, Plan, Price, Rate, Result, Rounding, Settlement,
    charge::{Charge, Origin, Source, Status, Tally},
    meter::{Pricer, Specs},
};
use gpmux_metering::{Completeness, Metric, Usage};
use std::{
    collections::BTreeMap,
    num::{NonZeroU32, NonZeroU64},
};

const NANO: Settlement = Settlement {
    quantum: NonZeroU32::MIN,
    rounding: Rounding::HalfEven,
};

/// All price books and plans, by ID.
#[derive(Debug, Clone)]
pub struct Catalog {
    books: BTreeMap<String, Book>,
    plans: BTreeMap<String, Plan>,
}

fn index<T>(
    items: Vec<Named<T>>,
    check: impl Fn(&T) -> Result<(), &'static str>,
) -> Result<BTreeMap<String, T>> {
    let mut found = BTreeMap::new();
    for Named { id, terms } in items {
        let valid = check(&terms).and(match found.contains_key(&id) {
            true => Err("the ID is used twice"),
            false => Ok(()),
        });
        if let Err(reason) = valid {
            return Err(Error::Invalid { id, reason });
        }
        found.insert(id, terms);
    }
    Ok(found)
}

impl Catalog {
    pub fn new(books: Vec<Named<Book>>, plans: Vec<Named<Plan>>) -> Result<Self> {
        let books = index(books, |book| {
            book.cards
                .iter()
                .try_for_each(|card| check(card.minimum >= 0, &card.prices))
        })?;
        let plans = index(plans, |plan| match plan {
            Plan::Free | Plan::StatisticsOnly => Ok(()),
            Plan::PerRequest(money) => check(money.nanos >= 0, &[]),
            Plan::Book {
                book,
                overrides,
                minimum,
                ..
            } if books.contains_key(book) => check(minimum.is_none_or(|n| n >= 0), overrides),
            Plan::Book { .. } => Err("the price book does not exist"),
        })?;
        Ok(Self { books, plans })
    }

    /// None if the plan never costs anything. Fails if it has no price for the
    /// model and operation.
    pub fn currency(
        &self,
        plan: &str,
        model: Option<&str>,
        operation: &str,
    ) -> Result<Option<&str>> {
        Ok(match self.plan(plan)? {
            Plan::Free | Plan::StatisticsOnly => None,
            Plan::Book { book, .. } => Some(&self.card(book, model, operation)?.0.currency),
            Plan::PerRequest(money) => Some(&money.currency),
        })
    }

    pub fn charge(
        &self,
        plan: &str,
        model: Option<&str>,
        operation: &str,
        usage: &Usage,
    ) -> Result<Charge> {
        Ok(match self.plan(plan)? {
            Plan::Free => Charge::new(Status::Free, Source::Contract),
            Plan::StatisticsOnly => Charge::new(Status::StatisticsOnly, Source::Contract),
            Plan::PerRequest(price) => {
                let requests = usage.quantities.get(&Metric::Requests);
                let mut tally = Tally::new();
                tally.add(
                    (Metric::Requests, Origin::Plan(0)),
                    requests.copied().unwrap_or(1),
                    price.nanos,
                    NonZeroU64::MIN,
                    Vec::new(),
                )?;
                tally.finish(Source::Contract, &price.currency, NANO, 0, true)?
            }
            Plan::Book {
                book: id,
                adjustments,
                overrides,
                minimum,
            } => {
                let (book, card) = self.card(id, model, operation)?;
                let tally = Pricer {
                    quantities: &usage.quantities,
                    specs: &Specs::resolve(card, usage),
                    card,
                    overrides,
                    adjustments,
                    tally: Tally::new(),
                }
                .run()?;
                let measured = usage.completeness == Completeness::Complete
                    || overrides
                        .iter()
                        .chain(&card.prices)
                        .all(|p| p.metric == Metric::Requests);
                let source = match book.subscription {
                    true => Source::Subscription,
                    false => Source::Contract,
                };
                let minimum = minimum.unwrap_or(card.minimum);
                tally.finish(source, &book.currency, book.settlement, minimum, measured)?
            }
        })
    }

    fn plan(&self, id: &str) -> Result<&Plan> {
        self.plans
            .get(id)
            .ok_or_else(|| Error::NoPlan(id.to_owned()))
    }

    fn card(&self, id: &str, model: Option<&str>, operation: &str) -> Result<(&Book, &Card)> {
        let book = self
            .books
            .get(id)
            .ok_or_else(|| Error::NoBook(id.to_owned()))?;
        let card = book.cards.iter().find(|card| card.covers(model, operation));
        let card = card.ok_or_else(|| Error::NoCard {
            book: id.to_owned(),
            model: model.map(str::to_owned),
            operation: operation.to_owned(),
        })?;
        Ok((book, card))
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
