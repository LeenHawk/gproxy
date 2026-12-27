use super::{
    Band, Book, Card, Error, Named, Price, Rate, Result, Tariff,
    charge::{Charge, Source, Status},
    meter::{Pricer, Specs},
};
use gyrcora_metering::{Completeness, Metric, Usage};
use std::collections::BTreeMap;

/// All price books, by ID.
#[derive(Debug, Clone)]
pub struct Catalog {
    books: BTreeMap<String, Book>,
}

impl Catalog {
    pub fn new(books: Vec<Named<Book>>) -> Result<Self> {
        let mut found = BTreeMap::new();
        for Named { id, terms } in books {
            let mut prices = terms.cards.iter().flat_map(|card| &card.prices);
            if !prices.all(valid) {
                let reason = "prices must not be negative and bands must ascend from zero";
                return Err(Error::Invalid { id, reason });
            }
            if found.insert(id.clone(), terms).is_some() {
                let reason = "the ID is used twice";
                return Err(Error::Invalid { id, reason });
            }
        }
        Ok(Self { books: found })
    }

    /// None if it is free. Fails if there is no price for the model and operation.
    pub fn currency(
        &self,
        tariff: &Tariff,
        model: Option<&str>,
        operation: &str,
    ) -> Result<Option<&str>> {
        Ok(match tariff {
            Tariff::Free => None,
            Tariff::Book(id) => Some(&self.card(id, model, operation)?.0.currency),
        })
    }

    pub fn charge(
        &self,
        tariff: &Tariff,
        model: Option<&str>,
        operation: &str,
        usage: &Usage,
    ) -> Result<Charge> {
        let Tariff::Book(id) = tariff else {
            return Ok(Charge {
                status: Status::Free,
                source: Source::Contract,
                amount: None,
            });
        };
        let (book, card) = self.card(id, model, operation)?;
        let specs = Specs::resolve(card, usage);
        let tally = Pricer::new(&usage.quantities, &specs, card).run()?;
        let measured = usage.completeness == Completeness::Complete
            || card.prices.iter().all(|p| p.metric == Metric::Requests);
        let source = match book.subscription {
            true => Source::Subscription,
            false => Source::Contract,
        };
        tally.finish(source, &book.currency, measured)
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

fn valid(price: &Price) -> bool {
    let bands_valid = |bands: &[Band]| {
        bands.first().is_some_and(|b| b.from == 0)
            && bands.is_sorted_by(|a, b| a.from < b.from)
            && bands.iter().all(|b| b.nanos >= 0)
    };
    match &price.rate {
        Rate::Flat(nanos) => *nanos >= 0,
        Rate::Whole(bands) | Rate::Graduated(bands) => bands_valid(bands),
    }
}
