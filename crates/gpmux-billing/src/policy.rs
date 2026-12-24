//! Policy selection for one bound identity. Prices, balances and I/O belong to the caller.
mod condition;
mod evaluate;
mod group;
mod trial;

pub use condition::{
    Audience, Condition, Exclude, ManagementAction, ManagementCondition, Resources, Scope,
    Selector, UpstreamModel,
};
pub use evaluate::{
    Applicable, Caller, Candidate, Denial, Dispatch, Quote, Request, Resource, Selected, Target,
};
pub use group::{
    Group, GroupConfig, GroupKind, GroupRefs, Groups, ModelMember, ProviderMember, UpstreamMember,
};
pub use trial::{CandidateTrial, PermissionHit, Ranking, Trial};

use crate::Identity;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PolicyRule"))]
pub struct Rule<T, W = Condition> {
    pub id: String,
    /// The organization that maintains this rule, within what the platform delegated to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub managed_by: Option<String>,
    #[serde(default)]
    pub disabled: bool,
    pub when: W,
    pub then: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Effect {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Permission {
    pub effect: Effect,
    #[serde(default)]
    pub priority: i32,
}

/// Which usage a limit counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LimitSide"))]
pub enum Side {
    Caller,
    Upstream,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum RuleKind {
    Permission,
    Strategy,
    Rewrite,
    Sell,
    Cost,
    CallerLimit,
    UpstreamLimit,
}

impl RuleKind {
    /// Reject conditions whose facts are unknown, or must not matter, when this kind is selected.
    fn supports(self, when: &Condition) -> bool {
        let no_credentials = when.credentials.is_none();
        match self {
            Self::Permission => no_credentials && when.keys.is_none(),
            Self::Strategy => when.request_only(),
            Self::Rewrite => no_credentials,
            Self::Sell | Self::CallerLimit => {
                no_credentials && when.upstream_models == Selector::default()
            }
            Self::Cost => {
                when.scope == Scope::Any
                    && when.users == Selector::default()
                    && when.keys.is_none()
                    && when.public_models == Selector::default()
            }
            Self::UpstreamLimit => true,
        }
    }
}

/// What an organization may configure for itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Delegation {
    pub id: String,
    pub organization: String,
    #[serde(default)]
    pub rules: Vec<RuleKind>,
    #[serde(default)]
    pub when: Condition,
    #[serde(default)]
    pub management: Vec<ManagementAction>,
}

/// Restricted objects by ID. Unlisted objects are only subject to permission rules.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Visibility {
    pub public_models: BTreeMap<String, Audience>,
    pub providers: BTreeMap<String, Audience>,
    pub credentials: BTreeMap<String, Audience>,
}

/// Limits carried by a key or grant. It only narrows what the user may do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Ceiling {
    pub when: Condition,
    pub management: Vec<ManagementAction>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PolicyRules"))]
pub struct Config {
    pub revision: u64,
    pub groups: GroupConfig,
    pub ceilings: BTreeMap<String, Ceiling>,
    pub visibility: Visibility,
    pub delegations: Vec<Delegation>,
    pub permissions: Vec<Rule<Permission>>,
    pub management: Vec<Rule<Permission, ManagementCondition>>,
    /// Scheduling policy IDs, first match wins.
    pub strategies: Vec<Rule<String>>,
    /// Rewrite rule IDs, every match applies in order.
    pub rewrites: Vec<Rule<Vec<String>>>,
    /// Price plan IDs, first match wins.
    pub sell: Vec<Rule<String>>,
    pub cost: Vec<Rule<String>>,
    pub limits: Vec<Rule<Side>>,
}

type GroupUse<'a> = (&'a str, (GroupKind, &'a str));

fn uses<T>(rules: &[Rule<T>]) -> impl Iterator<Item = GroupUse<'_>> {
    rules.iter().filter(|rule| !rule.disabled).flat_map(|rule| {
        rule.when
            .group_refs()
            .map(|group| (rule.id.as_str(), group))
    })
}

impl Config {
    fn group_uses(&self) -> impl Iterator<Item = GroupUse<'_>> {
        let audiences = [
            &self.visibility.public_models,
            &self.visibility.providers,
            &self.visibility.credentials,
        ];
        let audiences = audiences
            .into_iter()
            .flatten()
            .map(|(id, audience)| (id, &audience.users));
        let management = self
            .management
            .iter()
            .filter(|rule| !rule.disabled)
            .map(|rule| (&rule.id, &rule.when.users));
        let users = audiences.chain(management).flat_map(|(id, users)| {
            users
                .group_refs(GroupKind::User)
                .map(move |group| (id.as_str(), group))
        });
        let delegations = self.delegations.iter().flat_map(|item| {
            item.when
                .group_refs()
                .map(|group| (item.id.as_str(), group))
        });
        users
            .chain(delegations)
            .chain(
                self.ceilings.iter().flat_map(|(id, ceiling)| {
                    ceiling.when.group_refs().map(move |g| (id.as_str(), g))
                }),
            )
            .chain(uses(&self.permissions))
            .chain(uses(&self.strategies))
            .chain(uses(&self.rewrites))
            .chain(uses(&self.sell))
            .chain(uses(&self.cost))
            .chain(uses(&self.limits))
    }

    /// IDs of the active rules, delegations and restricted objects that depend on a group.
    pub fn references(&self, kind: GroupKind, group: &str) -> Vec<&str> {
        let mut owners: Vec<_> = self
            .group_uses()
            .filter(|(_, used)| *used == (kind, group))
            .map(|(owner, _)| owner)
            .collect();
        owners.sort_unstable();
        owners.dedup();
        owners
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("unknown policy {0}")]
    UnknownPolicy(String),
    #[error("duplicate id {0}")]
    Duplicate(String),
    #[error("group id {0:?} must use letters, digits and underscores")]
    GroupId(String),
    #[error("{owner} references unknown {kind:?} group {group}")]
    UnknownGroup {
        owner: String,
        kind: GroupKind,
        group: String,
    },
    #[error("{0} has a condition its action does not support")]
    Condition(String),
    #[error("{0} is not delegated to its organization")]
    NotDelegated(String),
}

#[derive(Clone, Debug)]
struct Entry<T, W = Condition> {
    rule: Rule<T, W>,
    /// The delegations of a managed rule. One of them must match along with the rule.
    bounds: Vec<W>,
}

impl<T, W> Entry<T, W> {
    fn matches(&self, test: impl Fn(&W) -> bool) -> bool {
        test(&self.rule.when) && (self.rule.managed_by.is_none() || self.bounds.iter().any(test))
    }
}

struct Compiler {
    delegations: Vec<Delegation>,
    ids: HashSet<String>,
}

impl Compiler {
    fn compile<T, W>(
        &mut self,
        rules: Vec<Rule<T, W>>,
        supports: impl Fn(&Rule<T, W>) -> bool,
        bound: impl Fn(&Delegation, &Rule<T, W>) -> Option<W>,
    ) -> Result<Vec<Entry<T, W>>, Error> {
        let mut entries = Vec::with_capacity(rules.len());
        for rule in rules {
            if !self.ids.insert(rule.id.clone()) {
                return Err(Error::Duplicate(rule.id));
            }
            if rule.disabled {
                continue;
            }
            if !supports(&rule) {
                return Err(Error::Condition(rule.id));
            }
            let bounds: Vec<_> = self
                .delegations
                .iter()
                .filter(|item| rule.managed_by.as_ref() == Some(&item.organization))
                .filter_map(|item| bound(item, &rule))
                .collect();
            if rule.managed_by.is_some() && bounds.is_empty() {
                return Err(Error::NotDelegated(rule.id));
            }
            entries.push(Entry { rule, bounds });
        }
        Ok(entries)
    }

    fn rules<T>(
        &mut self,
        rules: Vec<Rule<T>>,
        kind: impl Fn(&T) -> RuleKind,
    ) -> Result<Vec<Entry<T>>, Error> {
        self.compile(
            rules,
            |rule| kind(&rule.then).supports(&rule.when),
            |item, rule| {
                item.rules.contains(&kind(&rule.then)).then(|| Condition {
                    scope: Scope::Only(vec![item.organization.clone()]),
                    ..item.when.clone()
                })
            },
        )
    }

    fn management(
        &mut self,
        rules: Vec<Rule<Permission, ManagementCondition>>,
    ) -> Result<Vec<Entry<Permission, ManagementCondition>>, Error> {
        self.compile(
            rules,
            |_| true,
            |item, _| {
                (!item.management.is_empty()).then(|| ManagementCondition {
                    scope: Scope::Only(vec![item.organization.clone()]),
                    users: item.when.users.clone(),
                    actions: item.management.clone(),
                    resources: Resources::Organization,
                    ids: None,
                })
            },
        )
    }
}

fn by_priority<W>(mut rules: Vec<Entry<Permission, W>>) -> Vec<Entry<Permission, W>> {
    rules.sort_by_key(|entry| {
        let Permission { effect, priority } = entry.rule.then;
        (Reverse(priority), effect == Effect::Allow)
    });
    rules
}

/// One compiled revision. Clone it to change memberships while older calls keep their snapshot.
#[derive(Clone, Debug)]
pub struct Policy {
    revision: u64,
    groups: Groups,
    ceilings: BTreeMap<String, Ceiling>,
    visibility: Visibility,
    permissions: Vec<Entry<Permission>>,
    management: Vec<Entry<Permission, ManagementCondition>>,
    strategies: Vec<Entry<String>>,
    rewrites: Vec<Entry<Vec<String>>>,
    sell: Vec<Entry<String>>,
    cost: Vec<Entry<String>>,
    limits: Vec<Entry<Side>>,
}

impl Policy {
    pub fn new(config: Config) -> Result<Self, Error> {
        let groups = Groups::new(&config.groups)?;
        for (owner, (kind, group)) in config.group_uses() {
            groups.check(owner, kind, group)?;
        }
        let mut ids = HashSet::new();
        for item in &config.delegations {
            if !ids.insert(item.id.clone()) {
                return Err(Error::Duplicate(item.id.clone()));
            }
            // Costs follow the supply contract and never depend on the calling organization.
            let supported = item.when.scope.matches(Some(&item.organization))
                && item.when.credentials.is_none()
                && item
                    .rules
                    .iter()
                    .all(|kind| *kind != RuleKind::Cost && kind.supports(&item.when));
            if !supported {
                return Err(Error::Condition(item.id.clone()));
            }
        }
        let mut compiler = Compiler {
            delegations: config.delegations,
            ids,
        };
        Ok(Self {
            revision: config.revision,
            groups,
            ceilings: config.ceilings,
            visibility: config.visibility,
            permissions: by_priority(compiler.rules(config.permissions, |_| RuleKind::Permission)?),
            management: by_priority(compiler.management(config.management)?),
            strategies: compiler.rules(config.strategies, |_| RuleKind::Strategy)?,
            rewrites: compiler.rules(config.rewrites, |_| RuleKind::Rewrite)?,
            sell: compiler.rules(config.sell, |_| RuleKind::Sell)?,
            cost: compiler.rules(config.cost, |_| RuleKind::Cost)?,
            limits: compiler.rules(config.limits, |side| match side {
                Side::Caller => RuleKind::CallerLimit,
                Side::Upstream => RuleKind::UpstreamLimit,
            })?,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn groups(&self) -> &Groups {
        &self.groups
    }

    /// Change one user's groups without recompiling the rules.
    pub fn set_user_groups(
        &mut self,
        revision: u64,
        user: String,
        groups: Vec<String>,
    ) -> Result<(), Error> {
        self.groups.set_user(user, groups)?;
        self.revision = revision;
        Ok(())
    }

    /// Pass every ceiling on the entry: the key's, and also the grant's when it is backed by a key.
    pub fn caller<'a>(
        &'a self,
        identity: &'a Identity,
        ceilings: &'a [Ceiling],
    ) -> Result<Caller<'a>, Error> {
        for ceiling in ceilings {
            self.validate_ceiling(ceiling)?;
        }
        Ok(self.bind(identity, ceilings, None))
    }

    pub fn validate_ceiling(&self, ceiling: &Ceiling) -> Result<(), Error> {
        for (kind, group) in ceiling.when.group_refs() {
            self.groups.check("ceiling", kind, group)?;
        }
        Ok(())
    }

    pub fn ceiling(&self, id: &str) -> Result<&Ceiling, Error> {
        self.ceilings
            .get(id)
            .ok_or_else(|| Error::UnknownPolicy(id.into()))
    }

    /// The key carries a named, compiled policy. OAuth may narrow it further.
    pub fn restricted<'a>(
        &'a self,
        identity: &'a Identity,
        key_policy: Option<&str>,
        grant: Option<&'a Ceiling>,
    ) -> Result<Caller<'a>, Error> {
        let key = key_policy.map(|id| self.ceiling(id)).transpose()?;
        if let Some(grant) = grant {
            self.validate_ceiling(grant)?;
        }
        Ok(self.bind(
            identity,
            key.map(std::slice::from_ref).unwrap_or_default(),
            grant,
        ))
    }

    fn bind<'a>(
        &'a self,
        identity: &'a Identity,
        ceilings: &'a [Ceiling],
        grant: Option<&'a Ceiling>,
    ) -> Caller<'a> {
        Caller {
            policy: self,
            identity,
            ceilings,
            grant,
            groups: self.groups.user(&identity.user_id),
        }
    }
}
