//! Evaluates one policy against one snapshot. Rotation is the only state kept between decisions.
use crate::{
    Action, Candidate, Decision, DecisionView, Fields, Metrics, PolicyError, Provider, Scheduler,
    Trigger,
    policy::{Capacity, CredentialStrategy, Fallback, Policy, Select, Selection, Strategy},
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
        let (action, reason) = self.choose(strategy, view)?;
        Ok(Decision {
            rule: rule.map(|rule| rule.name.clone()),
            action,
            reason,
        })
    }
}

impl Runtime {
    fn choose(
        &self,
        strategy: &Strategy,
        view: &DecisionView<'_>,
    ) -> Result<(Action, String), PolicyError> {
        let on_failure = &strategy.on_failure;
        let steps: &[Fallback] = match (&view.trigger, on_failure) {
            (Trigger::Retry { .. }, Fallback::Stop) => {
                return Ok((Action::Stop, "policy does not retry failures".into()));
            }
            (Trigger::Retry { .. }, Fallback::NextCandidate) => {
                &[Fallback::NextCredential, Fallback::NextCandidate]
            }
            _ => std::slice::from_ref(on_failure),
        };
        let search = |fallback| Search {
            strategy,
            view,
            fallback,
        };
        for fallback in steps {
            let search = search(fallback);
            let Some(tier) = search.tier() else {
                continue;
            };
            if strategy.prefer_session
                && let Some((_, id)) = self.select(&search, tier, true)?
            {
                return Ok((Action::Select(id), "session affinity".into()));
            }
            if let Some((pool, id)) = self.select(&search, tier, false)? {
                return Ok((Action::Select(id), format!("pool {pool}")));
            }
        }
        if !search(on_failure).at_capacity() {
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
        tier: u32,
        session: bool,
    ) -> Result<Option<(&'a str, crate::CandidateId)>, PolicyError> {
        let Search { strategy, view, .. } = *search;
        for i in 0..strategy.pools.len().max(1) {
            let pool = strategy.pools.get(i);
            let providers = view
                .providers
                .iter()
                .filter(|p| p.tier == tier && pool.is_none_or(|pool| p.pool == pool))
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
            let own = provider.credential_strategy;
            let mut candidates: Vec<_> = provider
                .candidates
                .iter()
                .filter(|c| search.admits(provider, c))
                .map(|c| (c, search.fields(provider, Some(c))))
                .collect();
            let held = match own {
                None => session,
                Some(CredentialStrategy::RoundRobinAffinity) => {
                    candidates.iter().any(|(c, _)| c.session_affinity)
                }
                // The session stays with the provider, not with one credential.
                Some(_) => false,
            };
            if held {
                candidates.retain(|(c, _)| c.session_affinity);
            }
            let candidate = match own {
                None => self.pick(&strategy.credentials, candidates)?,
                Some(own) => {
                    strategy.credentials.retain_best(&mut candidates);
                    self.assign(own, view.session, candidates)
                }
            };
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

    fn assign<'a>(
        &self,
        strategy: CredentialStrategy,
        session: Option<&str>,
        mut ties: Vec<(&'a Candidate<'a>, Fields<'a>)>,
    ) -> Option<&'a Candidate<'a>> {
        match (strategy, session) {
            (CredentialStrategy::Sticky, Some(session)) => {
                let best = ties
                    .iter()
                    .max_by_key(|(c, _)| score(session, c.credential_id));
                return best.map(|(c, _)| *c);
            }
            (CredentialStrategy::EarliestReset, _) => {
                let reset = |c: &Candidate<'_>| c.metrics.quota_reset_millis;
                let first = ties.iter().filter_map(|(c, _)| reset(c)).min();
                if first.is_some() {
                    ties.retain(|(c, _)| reset(c) == first);
                }
            }
            _ => {}
        }
        match ties.len() {
            0 | 1 => ties.pop().map(|(c, _)| c),
            _ => Some(ties[self.next_turn(&ties)].0),
        }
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

/// The credential with the highest score serves the session. Every instance
/// agrees on it, and only the sessions of a lost credential move elsewhere.
fn score(session: &str, credential: &str) -> u64 {
    let bytes = session.bytes().chain([0]).chain(credential.bytes());
    let mut hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^ (hash >> 31)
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
    fallback: &'a Fallback,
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

    fn pooled(&self, provider: &Provider<'_>) -> bool {
        let pools = &self.strategy.pools;
        pools.is_empty() || pools.iter().any(|pool| pool == provider.pool)
    }

    /// The lowest tier with an eligible candidate in any pool.
    fn tier(&self) -> Option<u32> {
        let providers = self.view.providers.iter().filter(|p| self.pooled(p));
        providers.fold(None, |best, p| {
            let better = best.is_none_or(|tier| p.tier < tier)
                && self.admits_provider(p)
                && p.candidates.iter().any(|c| self.admits(p, c));
            if better { Some(p.tier) } else { best }
        })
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
            model,
            credential_id,
            ..
        } = self.view.trigger
        else {
            return true;
        };
        let same_provider = provider.id == failed_provider;
        let same_model = same_provider && provider.model == model;
        let same_credential = same_model && candidate.credential_id == credential_id;
        match self.fallback {
            Fallback::Stop => false,
            Fallback::SameCredential => same_credential,
            Fallback::NextCredential => same_model && !same_credential,
            Fallback::NextProvider => !same_provider,
            Fallback::NextCandidate => !same_credential,
        }
    }

    /// Whether some excluded candidate would qualify once its current load drains.
    fn at_capacity(&self) -> bool {
        self.view
            .providers
            .iter()
            .filter(|p| self.pooled(p))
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
