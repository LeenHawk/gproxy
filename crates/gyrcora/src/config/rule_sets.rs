//! Ordered rewrite selections that providers share. A set only names rewrites
//! of the document, so every definition exists once.
use super::Document;
use crate::billing::policy::{Condition, Rule, Selector};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RuleSet {
    pub id: String,
    pub name: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// They run in this order.
    #[serde(default)]
    pub groups: Vec<RewriteGroup>,
}

impl RuleSet {
    pub fn rewrites(&self) -> impl Iterator<Item = &String> {
        self.groups.iter().flat_map(|group| &group.rewrites)
    }
}

/// Rewrites of a set that belong together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RewriteGroup {
    /// Shown to operators, may be empty.
    #[serde(default)]
    pub name: String,
    /// Rewrite names in execution order.
    #[serde(default)]
    pub rewrites: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RuleSetBinding {
    pub rule_set: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

/// One application rule per provider with something to run. Appended to the
/// document's own rules, so the more specific edits of a provider come last.
pub(super) fn applications(document: &Document) -> impl Iterator<Item = Rule<Vec<String>>> {
    let sets: BTreeMap<_, _> = document
        .rule_sets
        .iter()
        .filter(|set| set.enabled)
        .map(|set| (set.id.as_str(), set))
        .collect();
    document
        .provider_rule_sets
        .iter()
        .filter_map(move |(provider, bindings)| {
            let then: Vec<_> = bindings
                .iter()
                .filter(|binding| binding.enabled)
                .filter_map(|binding| sets.get(binding.rule_set.as_str()))
                .flat_map(|set| set.rewrites().cloned())
                .collect();
            (!then.is_empty()).then(|| Rule {
                id: format!("provider_rule_sets:{provider}"),
                managed_by: None,
                disabled: false,
                when: Condition {
                    providers: Selector {
                        ids: Some(vec![provider.clone()]),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                then,
            })
        })
}
