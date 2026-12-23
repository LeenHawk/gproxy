use super::{Caller, Candidate, Denial, Dispatch, GroupRefs, Permission, Quote, Selected};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Trial<'a> {
    pub revision: u64,
    pub strategy: Ranking<'a>,
    pub limits: Vec<&'a str>,
    pub candidates: Vec<CandidateTrial<'a>>,
}

/// The effective rule and the matching rules it covers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Ranking<'a> {
    pub selected: Option<Selected<'a>>,
    pub covered: Vec<Selected<'a>>,
}

impl<'a> Ranking<'a> {
    fn new(mut matches: impl Iterator<Item = Selected<'a>>) -> Self {
        Self {
            selected: matches.next(),
            covered: matches.collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PermissionHit<'a> {
    pub rule: &'a str,
    #[serde(flatten)]
    pub permission: Permission,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CandidateTrial<'a> {
    pub provider: &'a str,
    pub upstream_model: Option<&'a str>,
    pub credential: &'a str,
    pub denial: Option<Denial<'a>>,
    /// Matching permission rules. The first one decides.
    pub permissions: Vec<PermissionHit<'a>>,
    pub price: Ranking<'a>,
    pub cost: Ranking<'a>,
    pub caller_limits: Vec<&'a str>,
    pub upstream_limits: Vec<&'a str>,
    pub rewrites: Vec<&'a str>,
    pub groups: GroupRefs,
}

impl<'a> Caller<'a> {
    /// Explain every candidate, denied ones included. Compare the trials of two policies to
    /// preview a change.
    pub fn trial(
        &'a self,
        operation: &'a str,
        public_model: Option<&'a str>,
        candidates: &[(Candidate<'a>, &'a str)],
    ) -> Trial<'a> {
        let admitted = self.request(operation, public_model);
        let request = self.resolve(operation, public_model);
        let rules = request.applicable();
        let candidates = candidates
            .iter()
            .map(|&(candidate, credential)| {
                let denial = match &admitted {
                    Err(denial) => Some(*denial),
                    Ok(admitted) => admitted.authorize(candidate).err(),
                };
                let denial = denial.or_else(|| {
                    (!credential.is_empty() && !self.can_use_credential(credential))
                        .then_some(Denial::Restricted)
                });
                let target = request.target(candidate);
                let Quote { limits, .. } = rules.quote(&target);
                let Dispatch {
                    limits: upstream_limits,
                    ..
                } = rules.dispatch(&target, credential);
                CandidateTrial {
                    provider: candidate.provider,
                    upstream_model: candidate.upstream_model,
                    credential,
                    denial,
                    permissions: request
                        .permissions
                        .iter()
                        .filter(|entry| entry.matches_target(&request, &target))
                        .map(|entry| PermissionHit {
                            rule: &entry.rule.id,
                            permission: entry.rule.then,
                        })
                        .collect(),
                    price: Ranking::new(rules.prices(&target)),
                    cost: Ranking::new(rules.costs(&target, credential)),
                    caller_limits: limits,
                    upstream_limits,
                    rewrites: rules.rewrites(&target),
                    groups: request.group_refs(&target),
                }
            })
            .collect();
        Trial {
            revision: self.policy.revision(),
            strategy: Ranking::new(request.strategies()),
            limits: rules.limits(),
            candidates,
        }
    }
}
