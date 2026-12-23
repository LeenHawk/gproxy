//! Evaluates one policy against one snapshot. Rotation is the only state kept between decisions.
use crate::{
    Action, Candidate, Decision, DecisionView, Fields, Metrics, PolicyError, Provider, Scheduler,
    Trigger,
    policy::{Capacity, Fallback, Policy, Select, Selection, Strategy},
};
use std::{
    collections::{HashMap, hash_map::RandomState},
    hash::BuildHasher,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use web_time::Instant;

/// Share one instance between requests so that round robin sees every selection.
#[derive(Default)]
pub struct Runtime {
    hasher: RandomState,
    turns: Mutex<Turns>,
}

#[derive(Default)]
struct Turns {
    clock: u64,
    last: HashMap<u64, u64>,
}

impl Scheduler for Runtime {
    fn decide(&self, policy: &Policy, view: &DecisionView<'_>) -> Result<Decision, PolicyError> {
        let rule = policy.rule(&view.request);
        let strategy = rule.map_or(&policy.default, |rule| &rule.strategy);
        let (action, reason) = self.choose(&Search { strategy, view })?;
        Ok(Decision {
            rule: rule.map(|rule| rule.name.clone()),
            action,
            reason,
        })
    }
}

impl Runtime {
    fn choose(&self, search: &Search<'_>) -> Result<(Action, String), PolicyError> {
        let Search { strategy, view } = search;
        if let (Trigger::Retry { .. }, Fallback::Stop) = (&view.trigger, &strategy.on_failure) {
            return Ok((Action::Stop, "policy does not retry failures".into()));
        }
        if strategy.prefer_session
            && let Some((_, id)) = self.select(search, true)?
        {
            return Ok((Action::Select(id), "session affinity".into()));
        }
        if let Some((pool, id)) = self.select(search, false)? {
            return Ok((Action::Select(id), format!("pool {pool}")));
        }
        if !search.at_capacity() {
            return Ok((Action::Stop, "no eligible candidate".into()));
        }
        let now = Instant::now();
        Ok(match strategy.on_capacity {
            Capacity::WaitMillis(wait) if now < view.deadline => {
                let until = now
                    .checked_add(Duration::from_millis(wait.get()))
                    .map_or(view.deadline, |until| until.min(view.deadline));
                (Action::WaitUntil(until), "waiting for capacity".into())
            }
            _ => (Action::Stop, "candidates are at capacity".into()),
        })
    }

    fn select<'a>(
        &self,
        search: &Search<'a>,
        session: bool,
    ) -> Result<Option<(&'a str, crate::CandidateId)>, PolicyError> {
        let Search { strategy, view } = *search;
        for i in 0..strategy.pools.len().max(1) {
            let pool = strategy.pools.get(i);
            let providers = view
                .providers
                .iter()
                .filter(|p| pool.is_none_or(|pool| p.pool == pool))
                .filter(|p| {
                    search.admits_provider(p)
                        && p.candidates
                            .iter()
                            .any(|c| (c.session_affinity || !session) && search.admits(p, c))
                })
                .map(|p| (p, search.fields(p, None)))
                .collect();
            let Some(provider) = self.pick(&strategy.providers, providers)? else {
                continue;
            };
            let candidates = provider
                .candidates
                .iter()
                .filter(|c| (c.session_affinity || !session) && search.admits(provider, c))
                .map(|c| (c, search.fields(provider, Some(c))))
                .collect();
            let candidate = self.pick(&strategy.credentials, candidates)?;
            return Ok(candidate.map(|c| (provider.pool, c.id)));
        }
        Ok(None)
    }

    fn pick<'a, T>(
        &self,
        selection: &Selection,
        mut ties: Vec<(&'a T, Fields<'a>)>,
    ) -> Result<Option<&'a T>, PolicyError> {
        selection.retain_best(&mut ties);
        ties.dedup_by(|(_, a), (_, b)| a.target() == b.target());
        if ties.len() < 2 {
            return Ok(ties.pop().map(|(item, _)| item));
        }
        let index = match selection.select {
            Select::First => 0,
            Select::RoundRobin => self.next_turn(&ties),
            Select::Random => draw(ties.iter().map(|_| 1))?,
            Select::WeightedRandom => {
                draw(ties.iter().map(|(_, f)| f.metrics().weight.unwrap_or(1)))?
            }
        };
        Ok(Some(ties[index].0))
    }

    /// The least recently selected target goes next. Unlike a cursor, this stays fair
    /// when the eligible set differs between requests.
    fn next_turn<T>(&self, ties: &[(&T, Fields<'_>)]) -> usize {
        let keys: Vec<_> = ties
            .iter()
            .map(|(_, fields)| self.hasher.hash_one(fields.target()))
            .collect();
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let index = (0..keys.len())
            .min_by_key(|&i| turns.last.get(&keys[i]).copied())
            .unwrap_or(0);
        turns.clock += 1;
        let turn = turns.clock;
        turns.last.insert(keys[index], turn);
        index
    }
}

/// Pick an index with probability proportional to its weight. The total must be positive.
fn draw(weights: impl Iterator<Item = u64> + Clone) -> Result<usize, PolicyError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|e| PolicyError {
        field: "select".into(),
        reason: format!("random source unavailable: {e}"),
    })?;
    let total: u128 = weights.clone().map(u128::from).sum();
    let mut left = u128::from_ne_bytes(bytes) % total;
    Ok(weights
        .take_while(|&weight| {
            let skip = left >= u128::from(weight);
            left = left.saturating_sub(weight.into());
            skip
        })
        .count())
}

#[derive(Clone, Copy)]
struct Search<'a> {
    strategy: &'a Strategy,
    view: &'a DecisionView<'a>,
}

impl<'a> Search<'a> {
    fn fields<'b>(
        &'b self,
        provider: &'b Provider<'b>,
        credential: Option<&'b Candidate<'b>>,
    ) -> Fields<'b> {
        Fields {
            request: &self.view.request,
            provider: Some(provider),
            credential,
        }
    }

    fn admits_provider(&self, provider: &Provider<'_>) -> bool {
        self.strategy.providers.admits(&self.fields(provider, None))
    }

    fn admits(&self, provider: &Provider<'_>, candidate: &Candidate<'_>) -> bool {
        self.follows_failure(provider, candidate)
            && self
                .strategy
                .credentials
                .admits(&self.fields(provider, Some(candidate)))
    }

    fn follows_failure(&self, provider: &Provider<'_>, candidate: &Candidate<'_>) -> bool {
        let Trigger::Retry {
            provider: failed_provider,
            credential_id,
            ..
        } = self.view.trigger
        else {
            return true;
        };
        let same_provider = provider.id == failed_provider;
        let same_credential = same_provider && candidate.credential_id == credential_id;
        match self.strategy.on_failure {
            Fallback::Stop => false,
            Fallback::SameCredential => same_credential,
            Fallback::NextCredential => same_provider && !same_credential,
            Fallback::NextProvider => !same_provider,
        }
    }

    /// Whether some excluded candidate would qualify once its current load drains.
    fn at_capacity(&self) -> bool {
        let pools = &self.strategy.pools;
        self.view
            .providers
            .iter()
            .filter(|p| pools.is_empty() || pools.iter().any(|pool| pool == p.pool))
            .any(|p| {
                let provider = Provider {
                    metrics: idle(p.metrics),
                    ..*p
                };
                self.admits_provider(&provider)
                    && p.candidates.iter().any(|c| {
                        let candidate = Candidate {
                            metrics: idle(c.metrics),
                            ..*c
                        };
                        self.admits(&provider, &candidate)
                    })
            })
    }
}

fn idle(metrics: Metrics) -> Metrics {
    Metrics {
        active_requests: metrics.active_requests.map(|_| 0),
        available_slots: metrics.available_slots.map(|_| u64::MAX),
        ..metrics
    }
}
