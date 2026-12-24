use super::{
    Audience, Ceiling, Effect, Entry, GroupRefs, ManagementAction, Permission, Policy, Side,
};
use crate::{Access, Identity};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Denial<'a> {
    /// The key or grant does not cover this call.
    Ceiling,
    /// The model, provider or credential is restricted to other callers.
    Restricted,
    Rule(&'a str),
    NoRule,
}

/// Leave the owner fields empty for resources of the platform itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct Resource<'a> {
    pub id: Option<&'a str>,
    pub organization: Option<&'a str>,
    pub user: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub provider: &'a str,
    pub channel: &'a str,
    pub upstream_model: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Selected<'a> {
    pub rule: &'a str,
    pub plan: &'a str,
}

impl<'a> From<&'a Entry<String>> for Selected<'a> {
    fn from(entry: &'a Entry<String>) -> Self {
        Self {
            rule: &entry.rule.id,
            plan: &entry.rule.then,
        }
    }
}

fn verdict<'a, W>(first: Option<&'a Entry<Permission, W>>) -> Result<&'a str, Denial<'a>> {
    let rule = &first.ok_or(Denial::NoRule)?.rule;
    match rule.then.effect {
        Effect::Allow => Ok(&rule.id),
        Effect::Deny => Err(Denial::Rule(&rule.id)),
    }
}

#[derive(Debug)]
pub struct Caller<'a> {
    pub(super) policy: &'a Policy,
    pub(super) identity: &'a Identity,
    pub(super) ceilings: &'a [Ceiling],
    pub(super) grant: Option<&'a Ceiling>,
    pub(super) groups: Vec<&'a str>,
}

impl<'a> Caller<'a> {
    fn restrictions(&self) -> impl Iterator<Item = &Ceiling> {
        self.ceilings.iter().chain(self.grant)
    }

    pub fn identity(&self) -> &'a Identity {
        self.identity
    }

    pub fn groups(&self) -> &[&'a str] {
        &self.groups
    }

    /// Returns the deciding rule. Keys and grants need the action in every ceiling.
    pub fn manage(
        &self,
        action: ManagementAction,
        resource: &Resource<'_>,
    ) -> Result<&'a str, Denial<'a>> {
        let mut ceilings = self.restrictions();
        let covered = ceilings.all(|item| item.management.contains(&action))
            && (self.identity.access == Access::Session
                || !self.ceilings.is_empty()
                || self.grant.is_some());
        if !covered {
            return Err(Denial::Ceiling);
        }
        let mut rules = self.policy.management.iter();
        verdict(rules.find(|entry| entry.matches(|when| when.matches(self, action, resource))))
    }

    /// Select request-side facts once and reject calls that no candidate could satisfy.
    pub fn request(
        &'a self,
        operation: &'a str,
        public_model: Option<&'a str>,
    ) -> Result<Request<'a>, Denial<'a>> {
        let mut request = self.resolve(operation, public_model);
        if !self
            .restrictions()
            .all(|item| item.when.matches_request(&request))
        {
            return Err(Denial::Ceiling);
        }
        if public_model.is_some_and(|id| !self.sees(&self.policy.visibility.public_models, id)) {
            return Err(Denial::Restricted);
        }
        let rules = &mut request.permissions;
        if let Some(last) = rules.iter().position(|entry| entry.request_only()) {
            rules.truncate(last + 1);
        }
        if !rules
            .iter()
            .any(|entry| entry.rule.then.effect == Effect::Allow)
        {
            verdict(rules.first().copied())?;
            return Err(Denial::NoRule);
        }
        Ok(request)
    }

    pub(super) fn resolve(&'a self, operation: &'a str, model: Option<&'a str>) -> Request<'a> {
        let mut request = Request {
            caller: self,
            operation,
            model,
            model_groups: model.map_or_else(Vec::new, |id| self.policy.groups.public_model(id)),
            permissions: Vec::new(),
        };
        request.permissions = request.filter(&self.policy.permissions);
        request
    }

    /// Whether to list a model: at least one candidate must be allowed.
    pub fn can_call(
        &self,
        operation: &str,
        public_model: &str,
        candidates: &[(Candidate<'_>, &str)],
    ) -> bool {
        self.request(operation, Some(public_model))
            .is_ok_and(|request| {
                candidates.iter().any(|&(item, credential)| {
                    self.can_use_credential(credential) && request.authorize(item).is_ok()
                })
            })
    }

    pub fn can_use_provider(&self, id: &str) -> bool {
        self.sees(&self.policy.visibility.providers, id)
    }

    pub fn can_use_credential(&self, id: &str) -> bool {
        self.sees(&self.policy.visibility.credentials, id)
            && self
                .restrictions()
                .all(|item| item.when.matches_credential(id))
    }

    fn sees(&self, restricted: &BTreeMap<String, Audience>, id: &str) -> bool {
        restricted
            .get(id)
            .is_none_or(|audience| audience.matches(self))
    }
}

#[derive(Debug)]
pub struct Request<'a> {
    pub(super) caller: &'a Caller<'a>,
    pub(super) operation: &'a str,
    pub(super) model: Option<&'a str>,
    pub(super) model_groups: Vec<&'a str>,
    pub(super) permissions: Vec<&'a Entry<Permission>>,
}

impl<T> Entry<T> {
    fn request_only(&self) -> bool {
        self.rule.when.request_only() && self.bounds.iter().all(|bound| bound.request_only())
    }

    /// The rule already matched the request. A delegation must cover request and target together.
    pub(super) fn matches_target(&self, request: &Request<'_>, target: &Target<'_>) -> bool {
        self.rule.when.matches_target(target)
            && (self.rule.managed_by.is_none()
                || self
                    .bounds
                    .iter()
                    .any(|bound| bound.matches_request(request) && bound.matches_target(target)))
    }
}

impl<'a> Request<'a> {
    pub fn caller(&self) -> &'a Caller<'a> {
        self.caller
    }
    pub fn model(&self) -> Option<&'a str> {
        self.model
    }
    pub fn operation(&self) -> &'a str {
        self.operation
    }

    fn filter<T>(&self, rules: &'a [Entry<T>]) -> Vec<&'a Entry<T>> {
        rules
            .iter()
            .filter(|entry| entry.matches(|when| when.matches_request(self)))
            .collect()
    }

    pub fn model_groups(&self) -> &[&'a str] {
        &self.model_groups
    }

    /// A local operation has no target. Only the first matching rule can
    /// grant it outright, and every key or grant must also be target-free.
    /// Otherwise authorization needs a real provider and credential.
    pub fn allows_local(&self) -> bool {
        self.permissions
            .first()
            .is_some_and(|entry| entry.rule.then.effect == Effect::Allow && entry.request_only())
            && self.caller.restrictions().all(|c| c.when.request_only())
    }

    /// Authorize the complete target. Repeat after a rewrite changes the upstream model.
    pub fn authorize(&self, candidate: Candidate<'a>) -> Result<Target<'a>, Denial<'a>> {
        let target = self.target(candidate);
        let caller = self.caller;
        if !caller
            .restrictions()
            .all(|item| item.when.matches_target(&target))
        {
            return Err(Denial::Ceiling);
        }
        if !caller.can_use_provider(candidate.provider) {
            return Err(Denial::Restricted);
        }
        let mut rules = self.permissions.iter().copied();
        let rule = verdict(rules.find(|entry| entry.matches_target(self, &target)))?;
        Ok(Target { rule, ..target })
    }

    pub(super) fn target(&self, candidate: Candidate<'a>) -> Target<'a> {
        let groups = &self.caller.policy.groups;
        Target {
            candidate,
            provider_groups: groups.provider(candidate.provider, candidate.channel),
            model_groups: candidate.upstream_model.map_or_else(Vec::new, |model| {
                groups.upstream_model(candidate.provider, model)
            }),
            rule: "",
        }
    }

    /// The first matching scheduling policy, or none for the default one.
    pub fn strategy(&self) -> Option<Selected<'a>> {
        self.strategies().next()
    }

    pub(super) fn strategies(&self) -> impl Iterator<Item = Selected<'a>> {
        self.caller
            .policy
            .strategies
            .iter()
            .filter(|entry| entry.matches(|when| when.matches_request(self)))
            .map(Selected::from)
    }

    /// Select the remaining rules once, then reuse them for every candidate and retry.
    pub fn applicable(&self) -> Applicable<'_, 'a> {
        let policy = self.caller.policy;
        Applicable {
            request: self,
            rewrites: self.filter(&policy.rewrites),
            sell: self.filter(&policy.sell),
            cost: self.filter(&policy.cost),
            limits: self.filter(&policy.limits),
        }
    }

    pub fn group_refs(&self, target: &Target<'_>) -> GroupRefs {
        let owned = |groups: &[&str]| groups.iter().map(|&id| id.into()).collect();
        GroupRefs {
            revision: self.caller.policy.revision,
            users: owned(&self.caller.groups),
            providers: owned(&target.provider_groups),
            public_models: owned(&self.model_groups),
            upstream_models: owned(&target.model_groups),
        }
    }
}

/// An authorized target, returned only by [`Request::authorize`].
#[derive(Clone, Debug)]
pub struct Target<'a> {
    pub(super) candidate: Candidate<'a>,
    pub(super) provider_groups: Vec<&'a str>,
    pub(super) model_groups: Vec<&'a str>,
    rule: &'a str,
}

impl<'a> Target<'a> {
    pub fn candidate(&self) -> Candidate<'a> {
        self.candidate
    }

    pub fn rule(&self) -> &'a str {
        self.rule
    }

    pub fn provider_groups(&self) -> &[&'a str] {
        &self.provider_groups
    }

    pub fn model_groups(&self) -> &[&'a str] {
        &self.model_groups
    }
}

/// Lock the price at the first dispatch. An exhausted limit excludes this candidate only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Quote<'a> {
    pub price: Option<Selected<'a>>,
    pub limits: Vec<&'a str>,
}

/// Select again for every upstream attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Dispatch<'a> {
    pub cost: Option<Selected<'a>>,
    pub limits: Vec<&'a str>,
}

#[derive(Debug)]
pub struct Applicable<'r, 'a> {
    request: &'r Request<'a>,
    rewrites: Vec<&'a Entry<Vec<String>>>,
    sell: Vec<&'a Entry<String>>,
    cost: Vec<&'a Entry<String>>,
    limits: Vec<&'a Entry<Side>>,
}

impl<'a> Applicable<'_, 'a> {
    pub fn request(&self) -> &Request<'a> {
        self.request
    }

    /// Caller limits that apply whichever candidate is chosen. An exhausted one rejects the call.
    pub fn limits(&self) -> Vec<&'a str> {
        self.limits
            .iter()
            .filter(|entry| entry.rule.then == Side::Caller && entry.request_only())
            .map(|entry| entry.rule.id.as_str())
            .collect()
    }

    pub fn quote(&self, target: &Target<'_>) -> Quote<'a> {
        Quote {
            price: self.prices(target).next(),
            limits: self
                .matching(&self.limits, target)
                .filter(|entry| entry.rule.then == Side::Caller && !entry.request_only())
                .map(|entry| entry.rule.id.as_str())
                .collect(),
        }
    }

    pub fn dispatch(&self, target: &Target<'_>, credential: &str) -> Dispatch<'a> {
        Dispatch {
            cost: self.costs(target, credential).next(),
            limits: self
                .matching(&self.limits, target)
                .filter(|entry| {
                    entry.rule.then == Side::Upstream
                        && entry.rule.when.matches_credential(credential)
                })
                .map(|entry| entry.rule.id.as_str())
                .collect(),
        }
    }

    /// Rewrite rule IDs in execution order, each listed once.
    pub fn rewrites(&self, target: &Target<'_>) -> Vec<&'a str> {
        let mut ids = Vec::new();
        for id in self
            .matching(&self.rewrites, target)
            .flat_map(|entry| &entry.rule.then)
        {
            if !ids.contains(&id.as_str()) {
                ids.push(id);
            }
        }
        ids
    }

    pub(super) fn prices(&self, target: &Target<'_>) -> impl Iterator<Item = Selected<'a>> {
        self.matching(&self.sell, target).map(Selected::from)
    }

    pub(super) fn costs(
        &self,
        target: &Target<'_>,
        credential: &str,
    ) -> impl Iterator<Item = Selected<'a>> {
        self.matching(&self.cost, target)
            .filter(move |entry| entry.rule.when.matches_credential(credential))
            .map(Selected::from)
    }

    fn matching<T>(
        &self,
        rules: &[&'a Entry<T>],
        target: &Target<'_>,
    ) -> impl Iterator<Item = &'a Entry<T>> {
        rules
            .iter()
            .copied()
            .filter(move |entry| entry.matches_target(self.request, target))
    }
}
