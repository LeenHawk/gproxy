//! Record the limits vendors report, so that scheduling and the paid-usage
//! policy of a credential can act on them.
use crate::{
    channel::builtin::{self, Limit},
    store::{
        Store,
        supply::{self, End, Kind, Level, Models, Observation, Reading, Scope, Source, Subject},
    },
};
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

const HEARTBEAT_MS: u64 = 300_000;

pub(in crate::standard) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[derive(Default)]
pub(in crate::standard) struct Observer {
    pub(super) store: Option<Store>,
    /// The readings last written from headers, by credential and dimension.
    recent: Mutex<HashMap<(String, String), Reading>>,
}

impl Observer {
    pub fn new(store: Store) -> Self {
        Self {
            store: Some(store),
            ..Default::default()
        }
    }

    /// Headers repeat the same limits on every response. Only a change or a
    /// heartbeat is written. A failed write must not fail the response.
    pub async fn record(&self, credential: &str, limits: Vec<Limit>, source: Source, sent: i64) {
        let Some(store) = &self.store else { return };
        let received = now_ms();
        let subject = Subject::credential(credential);
        let mut observations = Vec::new();
        {
            let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
            for limit in limits {
                let reading = reading(limit, source, sent, received);
                let key = (credential.to_owned(), reading.dimension.clone());
                if source == Source::Headers
                    && recent
                        .get(&key)
                        .is_some_and(|last| unchanged(last, &reading))
                {
                    continue;
                }
                recent.insert(key, reading.clone());
                observations.push(Observation {
                    subject: subject.clone(),
                    reading,
                });
            }
        }
        if observations.is_empty() {
            return;
        }
        if let Err(error) = store.observe_supply(&observations).await {
            self.recent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|(id, _), _| id != credential);
            tracing::warn!(%credential, %error, "could not record channel limits");
        }
    }

    /// The vendor reopened these limits. None names all of them. Throttling
    /// that followed from the exhausted limits ends as well.
    pub async fn reopen(
        &self,
        credential: &str,
        dimensions: Option<&[String]>,
    ) -> Result<(), crate::store::Error> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        if dimensions.is_some_and(<[String]>::is_empty) {
            return Ok(());
        }
        let subject = Subject::credential(credential);
        let supply = store.supply(&[credential]).await?;
        let now = now_ms();
        let observations: Vec<_> = supply
            .limits
            .get(&subject)
            .into_iter()
            .flatten()
            .map(|state| &state.reading)
            .filter(|reading| reading.exhausted() == Some(true))
            .filter(|reading| match reading.kind {
                Kind::Allowance => dimensions.is_none_or(|ids| ids.contains(&reading.dimension)),
                Kind::Rate => reading.dimension.starts_with("http/429/"),
            })
            .map(|reading| Observation {
                subject: subject.clone(),
                reading: Reading {
                    level: Level::Unknown,
                    exhausted: Some(false),
                    end: None,
                    source: Source::Query,
                    sent_at_ms: now,
                    received_at_ms: now,
                    ..reading.clone()
                },
            })
            .collect();
        store.observe_supply(&observations).await?;
        Ok(())
    }
}

fn unchanged(last: &Reading, next: &Reading) -> bool {
    let percent = |reading: &Reading| reading.used_share().map(|used| used / (supply::FULL / 100));
    let near = |a: i64, b: i64| a.abs_diff(b) < HEARTBEAT_MS;
    near(next.received_at_ms, last.received_at_ms)
        && match (last.end, next.end) {
            (Some(End::Resets(a)), Some(End::Resets(b)))
            | (Some(End::Expires(a)), Some(End::Expires(b))) => near(a, b),
            (a, b) => a == b,
        }
        && last.exhausted() == next.exhausted()
        && last.overage == next.overage
        && last.scope == next.scope
        && percent(last) == percent(next)
}

fn reading(limit: Limit, source: Source, sent: i64, received: i64) -> Reading {
    let operations = (!limit.every_operation()).then(|| {
        let mut covered: Vec<String> = super::wire::all()
            .filter(|operation| limit.covers(*operation))
            .map(|operation| operation.kind().as_str().to_owned())
            .collect();
        covered.sort_unstable();
        covered.dedup();
        covered
    });
    Reading {
        kind: Kind::Allowance,
        dimension: limit.dimension,
        scope: Scope {
            models: match limit.models {
                builtin::Models::All => Models::All,
                builtin::Models::Only(ids) => Models::Only(ids),
                builtin::Models::Except(ids) => Models::Except(ids),
                builtin::Models::Families(ids) => Models::Families(ids),
            },
            operations,
        },
        window_secs: limit.window_secs,
        level: match limit.level {
            builtin::Level::Unknown => Level::Unknown,
            builtin::Level::Used(used) => Level::Used(used),
            builtin::Level::Quota {
                unit,
                remaining,
                limit,
            } => Level::Quota {
                unit,
                remaining,
                limit,
            },
            builtin::Level::Balance { unit, remaining } => Level::Balance { unit, remaining },
        },
        exhausted: limit.exhausted,
        end: limit.end.map(|end| match end {
            builtin::End::Resets(at) => End::Resets(at),
            builtin::End::Expires(at) => End::Expires(at),
        }),
        overage: limit.payable,
        source,
        sent_at_ms: sent,
        received_at_ms: received,
    }
}
