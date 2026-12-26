//! The rules an organization maintains for itself, within its delegations.
//! Order, ownership and everything it cannot see stay with the platform.
use super::Document;
use crate::{
    billing::{
        policy::{
            Caller, Candidate, Config, Delegation, ManagementAction as Action, ManagementCondition,
            Permission, Resource, Resources, Rule, RuleKind, Scope, Side,
        },
        quota,
    },
    engine::accounting::{Constraint, Kind},
    management::ManagementError,
    store::ledger::Measure,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    slice,
};

type Result<T, E = ManagementError> = std::result::Result<T, E>;

/// Strategy and rewrite IDs the platform expressly offers to one organization.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Offers {
    /// Insert new organization rules before these platform rules.
    /// An absent anchor puts new rules after all platform rules.
    pub before_strategy: Option<String>,
    pub before_rewrite: Option<String>,
    pub strategies: Vec<String>,
    pub rewrites: Vec<String>,
}

/// What an administrator of the organization can write rules about.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OrganizationChoices"))]
pub struct Choices {
    pub rules: Vec<RuleKind>,
    pub management: Vec<Action>,
    pub models: Vec<String>,
    /// Currencies that a budget can count.
    pub currencies: Vec<String>,
    pub strategies: Vec<String>,
    pub rewrites: Vec<String>,
}

/// Reading omits the sections closed to the caller. Replacing keeps omitted
/// sections, and replaces the others as a whole.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct OrganizationRules {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<Rule<Permission>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub management: Option<Vec<Rule<Permission, ManagementCondition>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategies: Option<Vec<Rule<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewrites: Option<Vec<Rule<Vec<String>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Vec<Rule<Side>>>,
    /// By the ID of an entry in `limits`.
    pub constraints: BTreeMap<String, Constraint>,
}

pub fn read(
    document: &Document,
    organization: &str,
    caller: &Caller<'_>,
) -> Result<OrganizationRules> {
    let rules = &document.accounting.rules;
    let constraints = &document.accounting.constraints;
    let access = Access::new(&rules.delegations, organization, caller)?;
    let limits = access
        .edits_limits()
        .then(|| select(&rules.limits, |rule| access.limit(rule, constraints)));
    let constraints = limits
        .iter()
        .flatten()
        .filter_map(|rule| constraints.get_key_value(&rule.id))
        .map(|(id, constraint)| (id.clone(), constraint.clone()))
        .collect();
    Ok(OrganizationRules {
        permissions: access.read(
            Action::ManagePermissions,
            RuleKind::Permission,
            &rules.permissions,
        ),
        management: access
            .edits_management()
            .then(|| select(&rules.management, |rule| access.management(rule))),
        strategies: access.read(
            Action::ManageStrategies,
            RuleKind::Strategy,
            &rules.strategies,
        ),
        rewrites: access.read(Action::ManageRewrites, RuleKind::Rewrite, &rules.rewrites),
        limits,
        constraints,
    })
}

pub fn choices(document: &Document, organization: &str, caller: &Caller<'_>) -> Result<Choices> {
    let access = Access::new(&document.accounting.rules.delegations, organization, caller)?;
    let rules: Vec<_> = [
        (RuleKind::Permission, Action::ManagePermissions),
        (RuleKind::CallerLimit, Action::ManageLimits),
        (RuleKind::UpstreamLimit, Action::ManageLimits),
        (RuleKind::Strategy, Action::ManageStrategies),
        (RuleKind::Rewrite, Action::ManageRewrites),
    ]
    .into_iter()
    .filter(|(kind, action)| access.edits(*action, *kind))
    .map(|(kind, _)| kind)
    .collect();
    let mut management = Vec::new();
    if access.edits_management() {
        for action in access.delegations.iter().flat_map(|item| &item.management) {
            if !management.contains(action) && access.manages(*action) {
                management.push(*action);
            }
        }
    }
    let offers = document.offers.get(organization);
    let offered = |kind, list: fn(&Offers) -> &Vec<String>| {
        offers
            .filter(|_| rules.contains(&kind))
            .map(|offers| list(offers).clone())
            .unwrap_or_default()
    };
    let books = &document.accounting.books;
    let currencies: BTreeSet<_> = books.iter().map(|book| &book.terms.currency).collect();
    Ok(Choices {
        strategies: offered(RuleKind::Strategy, |offers| &offers.strategies),
        rewrites: offered(RuleKind::Rewrite, |offers| &offers.rewrites),
        models: models(document, caller),
        currencies: currencies.into_iter().cloned().collect(),
        rules,
        management,
    })
}

/// The public models the caller finds in the model list.
pub(crate) fn models(document: &Document, caller: &Caller<'_>) -> Vec<String> {
    let mut found = BTreeSet::new();
    for provider in document.providers.iter().filter(|item| item.enabled) {
        for (product, native) in provider.routed_models() {
            let candidate = Candidate {
                provider: &provider.id,
                channel: &provider.channel,
                upstream_model: Some(native),
            };
            let candidates: Vec<_> = provider
                .credentials
                .iter()
                .map(|credential| (candidate, credential.id.as_str()))
                .collect();
            if !found.contains(product) && caller.can_call("list_models", product, &candidates) {
                found.insert(product.clone());
            }
        }
    }
    found.into_iter().collect()
}

/// The document is unchanged on error. Compile it before publishing.
pub fn replace(
    document: &mut Document,
    organization: &str,
    caller: &Caller<'_>,
    rules: OrganizationRules,
) -> Result<()> {
    let offered = document.offers.get(organization);
    let accounting = &mut document.accounting;
    let constraints = &mut accounting.constraints;
    let Config {
        delegations,
        permissions,
        management,
        strategies,
        rewrites,
        limits,
        ..
    } = &mut accounting.rules;
    let access = Access::new(delegations, organization, caller)?;

    if let Some(new) = &rules.permissions {
        access.open(Action::ManagePermissions, RuleKind::Permission)?;
        access.check(permissions, new, |rule| access.scoped(&rule.when.scope))?;
    }
    if let Some(new) = &rules.management {
        access.check_management(management, new)?;
    }
    if let Some(new) = &rules.strategies {
        access.open(Action::ManageStrategies, RuleKind::Strategy)?;
        access.check_choices(
            strategies,
            new,
            slice::from_ref,
            offered.map(|o| o.strategies.as_slice()),
        )?;
    }
    if let Some(new) = &rules.rewrites {
        access.open(Action::ManageRewrites, RuleKind::Rewrite)?;
        access.check_choices(
            rewrites,
            new,
            Vec::as_slice,
            offered.map(|o| o.rewrites.as_slice()),
        )?;
    }
    let editable: HashSet<String> = limits
        .iter()
        .filter(|rule| access.limit(rule, constraints))
        .map(|rule| rule.id.clone())
        .collect();
    access.check_limits(limits, constraints, &editable, &rules)?;

    let owned = |managed_by: &Option<String>| managed_by.as_deref() == Some(organization);
    if let Some(new) = rules.permissions {
        merge(permissions, new, |rule| owned(&rule.managed_by), None);
    }
    if let Some(new) = rules.management {
        merge(management, new, |rule| access.management(rule), None);
    }
    if let Some(new) = rules.strategies {
        merge(
            strategies,
            new,
            |rule| owned(&rule.managed_by),
            offered.and_then(|o| o.before_strategy.as_deref()),
        );
    }
    if let Some(new) = rules.rewrites {
        merge(
            rewrites,
            new,
            |rule| owned(&rule.managed_by),
            offered.and_then(|o| o.before_rewrite.as_deref()),
        );
    }
    if let Some(new) = rules.limits {
        merge(limits, new, |rule| editable.contains(&rule.id), None);
        constraints.retain(|id, _| !editable.contains(id));
        constraints.extend(rules.constraints);
    }
    Ok(())
}

/// What one administrator may edit for the organization of the session.
struct Access<'a> {
    organization: &'a str,
    caller: &'a Caller<'a>,
    delegations: Vec<&'a Delegation>,
}

impl<'a> Access<'a> {
    fn new(
        delegations: &'a [Delegation],
        organization: &'a str,
        caller: &'a Caller<'a>,
    ) -> Result<Self> {
        if caller.identity().organization_id.as_deref() != Some(organization) {
            return Err(ManagementError::Forbidden);
        }
        Ok(Self {
            organization,
            caller,
            delegations: delegations
                .iter()
                .filter(|item| item.organization == organization)
                .collect(),
        })
    }

    fn manages(&self, action: Action) -> bool {
        let resource = Resource {
            organization: Some(self.organization),
            ..Default::default()
        };
        self.caller.manage(action, &resource).is_ok()
    }

    fn delegates(&self, kind: RuleKind) -> bool {
        self.delegations
            .iter()
            .any(|item| item.rules.contains(&kind))
    }

    fn edits(&self, action: Action, kind: RuleKind) -> bool {
        self.delegates(kind) && self.manages(action)
    }

    fn edits_management(&self) -> bool {
        self.delegations
            .iter()
            .any(|item| !item.management.is_empty())
            && self.manages(Action::ManagePermissions)
    }

    fn edits_limits(&self) -> bool {
        (self.delegates(RuleKind::CallerLimit) || self.delegates(RuleKind::UpstreamLimit))
            && self.manages(Action::ManageLimits)
    }

    fn open(&self, action: Action, kind: RuleKind) -> Result<()> {
        permit(self.edits(action, kind))
    }

    fn owns<T, W>(&self, rule: &Rule<T, W>) -> bool {
        rule.managed_by.as_deref() == Some(self.organization)
    }

    fn management(&self, rule: &Rule<Permission, ManagementCondition>) -> bool {
        self.owns(rule)
            && rule.when.actions.iter().all(|action| {
                self.delegations
                    .iter()
                    .any(|item| item.management.contains(action))
            })
    }

    /// A budget over upstream money reveals what the platform spends.
    fn limit(&self, rule: &Rule<Side>, constraints: &BTreeMap<String, Constraint>) -> bool {
        self.owns(rule)
            && match rule.then {
                Side::Caller => self.delegates(RuleKind::CallerLimit),
                Side::Upstream => {
                    let kind = constraints.get(&rule.id).map(|item| &item.kind);
                    let measure = match kind {
                        Some(Kind::Budget { measure, .. }) => Some(measure),
                        _ => None,
                    };
                    self.delegates(RuleKind::UpstreamLimit)
                        && (!matches!(measure, Some(Measure::Money(_)))
                            || self.manages(Action::ViewBilling))
                }
            }
    }

    fn read<T: Clone>(
        &self,
        action: Action,
        kind: RuleKind,
        rules: &[Rule<T>],
    ) -> Option<Vec<Rule<T>>> {
        self.edits(action, kind)
            .then(|| select(rules, |rule| self.owns(rule)))
    }

    /// Rules the platform accepted earlier may be sent back as they are.
    fn check<T: PartialEq, W: PartialEq>(
        &self,
        old: &[Rule<T, W>],
        new: &[Rule<T, W>],
        valid: impl Fn(&Rule<T, W>) -> Result<(), &'static str>,
    ) -> Result<()> {
        for rule in new {
            if !self.owns(rule) {
                return Err(invalid(&rule.id, "must be managed by this organization"));
            }
            if !old.contains(rule) {
                valid(rule).map_err(|reason| invalid(&rule.id, reason))?;
            }
        }
        Ok(())
    }

    fn scoped(&self, scope: &Scope) -> Result<(), &'static str> {
        let local = match scope {
            Scope::Any => true,
            Scope::Only(ids) => ids.iter().all(|id| id == self.organization),
            Scope::Personal | Scope::Except(_) => false,
        };
        local.then_some(()).ok_or("reaches beyond the organization")
    }

    /// Nobody can hand out, take away or lift a denial of authority they lack.
    fn check_management(
        &self,
        old: &[Rule<Permission, ManagementCondition>],
        new: &[Rule<Permission, ManagementCondition>],
    ) -> Result<()> {
        permit(self.edits_management())?;
        self.check(old, new, |rule| {
            self.scoped(&rule.when.scope)?;
            if !matches!(
                rule.when.resources,
                Resources::Own | Resources::Organization
            ) {
                return Err("reaches beyond the organization");
            }
            self.management(rule)
                .then_some(())
                .ok_or("actions are not delegated")
        })?;
        let removed = old
            .iter()
            .filter(|rule| self.management(rule) && !new.contains(rule));
        let added = new.iter().filter(|rule| !old.contains(rule));
        let mut actions = removed.chain(added).flat_map(|rule| &rule.when.actions);
        permit(actions.all(|action| self.manages(*action)))
    }

    fn check_choices<T: PartialEq>(
        &self,
        old: &[Rule<T>],
        new: &[Rule<T>],
        ids: impl Fn(&T) -> &[String],
        offers: Option<&[String]>,
    ) -> Result<()> {
        let offered = offers.unwrap_or_default();
        self.check(old, new, |rule| {
            self.scoped(&rule.when.scope)?;
            ids(&rule.then)
                .iter()
                .all(|id| offered.contains(id))
                .then_some(())
                .ok_or("selects something not offered to the organization")
        })
    }

    fn check_limits(
        &self,
        old: &[Rule<Side>],
        constraints: &BTreeMap<String, Constraint>,
        editable: &HashSet<String>,
        rules: &OrganizationRules,
    ) -> Result<()> {
        let new = rules.limits.as_deref().unwrap_or_default();
        if let Some(id) = rules
            .constraints
            .keys()
            .find(|id| !new.iter().any(|rule| rule.id == **id))
        {
            return Err(invalid(id, "has no limit"));
        }
        if rules.limits.is_none() {
            return Ok(());
        }
        permit(self.edits_limits())?;
        self.check(old, new, |rule| self.scoped(&rule.when.scope))?;
        for rule in new {
            if !self.limit(rule, &rules.constraints) {
                return Err(invalid(&rule.id, "is not delegated"));
            }
            let current = constraints.get(&rule.id);
            if current.is_some() && !editable.contains(&rule.id) {
                return Err(invalid(&rule.id, "is already in use"));
            }
            let Some(constraint) = rules.constraints.get(&rule.id) else {
                continue;
            };
            // A user's own total spans organizations.
            let shared = matches!(
                constraint.scope,
                quota::Scope::User | quota::Scope::Personal
            );
            if shared && current.is_none_or(|item| item.scope != constraint.scope) {
                return Err(invalid(&rule.id, "counts beyond the organization"));
            }
        }
        Ok(())
    }
}

fn permit(allowed: bool) -> Result<()> {
    allowed.then_some(()).ok_or(ManagementError::Forbidden)
}

fn invalid(id: &str, reason: &str) -> ManagementError {
    ManagementError::InvalidField {
        field: id.to_owned(),
        reason: reason.to_owned(),
    }
}

fn select<T: Clone, W: Clone>(
    rules: &[Rule<T, W>],
    visible: impl Fn(&Rule<T, W>) -> bool,
) -> Vec<Rule<T, W>> {
    rules.iter().filter(|rule| visible(rule)).cloned().collect()
}

/// Refill the positions of the replaced rules in the new order. Additional
/// rules follow the last slot or the platform-defined insertion point.
fn merge<T, W>(
    rules: &mut Vec<Rule<T, W>>,
    new: Vec<Rule<T, W>>,
    replaced: impl Fn(&Rule<T, W>) -> bool,
    before: Option<&str>,
) {
    let mut merged = Vec::with_capacity(rules.len() + new.len());
    let mut new = new.into_iter();
    let mut last = None;
    for rule in rules.drain(..) {
        if replaced(&rule) {
            merged.extend(new.next());
            last = Some(merged.len());
        } else {
            merged.push(rule);
        }
    }
    let end = last
        .or_else(|| {
            before.and_then(|id| {
                merged
                    .iter()
                    .position(|rule| rule.id == id && rule.managed_by.is_none())
            })
        })
        .unwrap_or(merged.len());
    merged.splice(end..end, new);
    *rules = merged;
}
