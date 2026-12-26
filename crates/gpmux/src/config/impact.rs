//! Compare effective rule order at publication time. Positions relative to
//! another organization's rules do not affect the current organization.
use super::Document;
use crate::billing::policy::Rule;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Impact {
    pub global: bool,
    pub organizations: BTreeSet<String>,
    pub sections: Vec<String>,
}

type Ordered<'a, T, W> = BTreeMap<Option<&'a str>, Vec<(usize, &'a Rule<T, W>)>>;

fn ordered<T, W>(rules: &[Rule<T, W>]) -> Ordered<'_, T, W> {
    let mut result = BTreeMap::new();
    let mut position = 0;
    for rule in rules {
        result
            .entry(rule.managed_by.as_deref())
            .or_insert_with(Vec::new)
            .push((position, rule));
        position += usize::from(rule.managed_by.is_none());
    }
    result
}

impl Impact {
    fn affected(&mut self, org: Option<&str>) {
        if let Some(org) = org {
            self.organizations.insert(org.to_owned());
        } else {
            self.global = true;
        }
    }
    fn rules<T: PartialEq, W: PartialEq>(
        &mut self,
        name: &str,
        old: &[Rule<T, W>],
        new: &[Rule<T, W>],
    ) {
        if old == new {
            return;
        }
        self.sections.push(name.into());
        let mut previous = ordered(old);
        for (scope, next) in ordered(new) {
            if previous.remove(&scope).as_ref() != Some(&next) {
                self.affected(scope);
            }
        }
        for scope in previous.keys() {
            self.affected(*scope);
        }
    }

    pub fn between(old: &Document, new: &Document) -> Self {
        let mut impact = Self::default();
        let (a, b) = (&old.accounting, &new.accounting);
        let (left, right) = (&a.rules, &b.rules);
        for (name, changed, global) in [
            ("network", old.network != new.network, true),
            ("clients", old.clients != new.clients, true),
            ("providers", old.providers != new.providers, true),
            ("mcp_servers", old.mcp_servers != new.mcp_servers, true),
            (
                "execution",
                old.execution != new.execution || old.session_ttl_secs != new.session_ttl_secs,
                true,
            ),
            (
                "scheduling",
                old.strategies != new.strategies || old.default_strategy != new.default_strategy,
                true,
            ),
            ("rewrites", old.rewrites != new.rewrites, true),
            (
                "rule_sets",
                old.rule_sets != new.rule_sets || old.provider_rule_sets != new.provider_rule_sets,
                true,
            ),
            ("groups", left.groups != right.groups, true),
            (
                "visibility",
                left.visibility != right.visibility || left.ceilings != right.ceilings,
                true,
            ),
            ("delegations", left.delegations != right.delegations, true),
            ("prices", a.books != b.books, true),
            ("credentials", a.credentials != b.credentials, true),
            (
                "capture",
                old.capture != new.capture
                    || old.trace != new.trace
                    || old.redaction != new.redaction,
                true,
            ),
            ("retention", old.retention != new.retention, false),
            ("tokenizers", old.tokenizers != new.tokenizers, false),
            ("instance", old.instance != new.instance, false),
            ("offers", old.offers != new.offers, false),
        ] {
            if changed {
                impact.sections.push(name.into());
                impact.global |= global;
            }
        }
        impact.rules("permissions", &left.permissions, &right.permissions);
        impact.rules("management", &left.management, &right.management);
        impact.rules("strategy_rules", &left.strategies, &right.strategies);
        impact.rules("rewrite_rules", &left.rewrites, &right.rewrites);
        impact.rules("price_rules", &left.prices, &right.prices);
        impact.rules("limits", &left.limits, &right.limits);
        if a.constraints != b.constraints {
            impact.sections.push("constraints".into());
            for rule in left.limits.iter().chain(&right.limits) {
                if a.constraints.get(&rule.id) != b.constraints.get(&rule.id) {
                    impact.affected(rule.managed_by.as_deref());
                }
            }
        }
        impact
    }
}
