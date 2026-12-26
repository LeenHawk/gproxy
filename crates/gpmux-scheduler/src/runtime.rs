//! Decides on one snapshot at a time. Turns are the only state kept between decisions.
use crate::{
    Action, Candidate, CandidateId, Capacity, CredentialStrategy, Fallback, Provider, Scheduling,
    View,
};
use std::{
    collections::{HashMap, hash_map::RandomState},
    hash::{BuildHasher, Hash},
    sync::{Mutex, PoisonError},
    time::Duration,
};
use web_time::Instant;

/// Share one instance between requests so that turns count every selection.
#[derive(Default)]
pub struct Runtime {
    hasher: RandomState,
    turns: Mutex<Turns>,
}

#[derive(Default)]
struct Turns {
    clock: u64,
    last: HashMap<u64, u64>,
    /// How far each group, and each target within it, has advanced.
    shares: HashMap<u64, u128>,
}

/// The advance of a target of weight 1.
const STRIDE: u128 = 1 << 64;

impl Runtime {
    pub fn decide(&self, scheduling: &Scheduling, view: &View<'_>) -> Action {
        let steps: &[Fallback] = match (&view.failed, scheduling.on_failure) {
            (Some(_), Fallback::Stop) => return Action::Stop,
            (Some(_), Fallback::NextCandidate) => {
                &[Fallback::NextCredential, Fallback::NextCandidate]
            }
            _ => std::slice::from_ref(&scheduling.on_failure),
        };
        let search = |fallback| Search { view, fallback };
        for &fallback in steps {
            let search = search(fallback);
            let Some(tier) = search.tier() else {
                continue;
            };
            let held = scheduling
                .prefer_session
                .then(|| self.select(&search, tier, true))
                .flatten();
            if let Some(id) = held.or_else(|| self.select(&search, tier, false)) {
                return Action::Select(id);
            }
        }
        if !search(scheduling.on_failure).at_capacity() {
            return Action::Stop;
        }
        let now = Instant::now();
        match scheduling.on_capacity {
            Capacity::WaitMillis(wait) if now < view.deadline => Action::WaitUntil(
                now.checked_add(Duration::from_millis(wait.get()))
                    .map_or(view.deadline, |until| until.min(view.deadline)),
            ),
            _ => Action::Stop,
        }
    }

    fn select(&self, search: &Search<'_>, tier: u32, session: bool) -> Option<CandidateId> {
        let providers = search.view.providers.iter().filter(|p| {
            p.tier == tier
                && p.weight != Some(0)
                && p.candidates
                    .iter()
                    .any(|c| (c.session_affinity || !session) && search.admits(p, c))
        });
        let providers: Vec<_> = providers.collect();
        let provider = self.share(
            ("route", search.view.model, tier),
            &providers,
            |p| (p.id, p.model),
            |p| p.weight,
        )?;
        let mut candidates: Vec<_> = provider
            .candidates
            .iter()
            .filter(|c| search.admits(provider, c))
            .collect();
        let held = match provider.credential_strategy {
            None => session,
            Some(CredentialStrategy::RoundRobinAffinity) => {
                candidates.iter().any(|c| c.session_affinity)
            }
            // The session stays with the provider, not with one credential.
            Some(_) => false,
        };
        if held {
            candidates.retain(|c| c.session_affinity);
        }
        let candidate = match provider.credential_strategy {
            None => self.share(
                ("credentials", provider.id),
                &candidates,
                |c| c.credential_id,
                |c| c.weight,
            ),
            Some(own) => self.assign(own, search.view.session, provider.id, candidates),
        };
        candidate.map(|c| c.id)
    }

    fn assign<'a>(
        &self,
        strategy: CredentialStrategy,
        session: Option<&str>,
        provider: &str,
        mut ties: Vec<&'a Candidate<'a>>,
    ) -> Option<&'a Candidate<'a>> {
        match (strategy, session) {
            (CredentialStrategy::Sticky, Some(session)) => {
                return ties
                    .into_iter()
                    .max_by_key(|c| score(session, c.credential_id));
            }
            (CredentialStrategy::EarliestReset, _) => {
                let first = ties.iter().filter_map(|c| c.quota_reset_millis).min();
                if first.is_some() {
                    ties.retain(|c| c.quota_reset_millis == first);
                }
            }
            _ => {}
        }
        match ties.len() {
            0 | 1 => ties.pop(),
            _ => Some(ties[self.next_turn(provider, &ties)]),
        }
    }

    /// Targets take turns, each as often as its weight says. A missing weight counts as 1.
    /// One that was away continues from now and does not catch up.
    fn share<'a, T, K: Hash>(
        &self,
        group: impl Hash,
        items: &[&'a T],
        key: impl Fn(&'a T) -> K,
        weight: impl Fn(&T) -> Option<u64>,
    ) -> Option<&'a T> {
        if items.len() < 2 {
            return items.first().copied();
        }
        let group = self.hasher.hash_one(group);
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let now = turns.shares.get(&group).copied().unwrap_or_default();
        let (at, key, item) = items
            .iter()
            .map(|&item| {
                let key = self.hasher.hash_one((group, key(item)));
                let at = turns.shares.get(&key).map_or(now, |at| now.max(*at));
                (at, key, item)
            })
            .min_by_key(|(at, ..)| *at)?;
        let step = STRIDE / u128::from(weight(item).unwrap_or(1).max(1));
        turns.shares.insert(group, at);
        turns.shares.insert(key, at + step);
        Some(item)
    }

    /// The least recently selected credential goes next. Unlike a cursor, this stays fair
    /// when the eligible set differs between requests.
    fn next_turn(&self, provider: &str, ties: &[&Candidate<'_>]) -> usize {
        let keys: Vec<_> = ties
            .iter()
            .map(|c| self.hasher.hash_one((provider, c.credential_id)))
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

#[derive(Clone, Copy)]
struct Search<'a> {
    view: &'a View<'a>,
    fallback: Fallback,
}

impl Search<'_> {
    /// The lowest tier with an eligible candidate.
    fn tier(&self) -> Option<u32> {
        let providers = self.view.providers.iter().filter(|p| p.weight != Some(0));
        providers
            .filter(|p| p.candidates.iter().any(|c| self.admits(p, c)))
            .map(|p| p.tier)
            .min()
    }

    fn admits(&self, provider: &Provider<'_>, candidate: &Candidate<'_>) -> bool {
        candidate.available_slots != Some(0) && self.qualifies(provider, candidate)
    }

    /// A weight of 0 takes a credential out of use, whatever the strategy.
    fn qualifies(&self, provider: &Provider<'_>, candidate: &Candidate<'_>) -> bool {
        candidate.weight != Some(0) && self.follows_failure(provider, candidate)
    }

    fn follows_failure(&self, provider: &Provider<'_>, candidate: &Candidate<'_>) -> bool {
        let Some(failed) = self.view.failed else {
            return true;
        };
        let same_provider = provider.id == failed.provider;
        let same_model = same_provider && provider.model == failed.model;
        let same_credential = same_model && candidate.credential_id == failed.credential_id;
        match self.fallback {
            Fallback::Stop => false,
            Fallback::SameCredential => same_credential,
            Fallback::NextCredential => same_model && !same_credential,
            Fallback::NextProvider => !same_provider,
            Fallback::NextCandidate => !same_credential,
        }
    }

    /// Whether some full candidate would qualify once a slot is free.
    fn at_capacity(&self) -> bool {
        self.view
            .providers
            .iter()
            .filter(|p| p.weight != Some(0))
            .any(|p| p.candidates.iter().any(|c| self.qualifies(p, c)))
    }
}
