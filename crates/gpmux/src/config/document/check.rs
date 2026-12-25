//! References between the parts of a document. An unknown ID would silently
//! match nothing, which turns a denial or a restriction into a grant.
use super::{Document, invalid};
use crate::{
    billing::{
        policy::{Condition, Group, ModelMember, ProviderMember, Rule, Scope, Selector, Side},
        pricing::Plan,
        quota,
    },
    engine::accounting::{self, Constraint, Kind},
    expression::{self, Expression},
    management::ManagementError,
    observability,
    rewrite::{self, Action},
    scheduler::policy::{Order, Policy, Strategy},
    store::ledger::{Enforcement, Measure},
};
use std::{collections::HashSet, fmt::Arguments};

type Result<T = ()> = std::result::Result<T, ManagementError>;

struct Ids<'a> {
    kind: &'static str,
    ids: HashSet<&'a str>,
}

impl<'a> Ids<'a> {
    fn new(kind: &'static str, ids: impl IntoIterator<Item = &'a String>) -> Self {
        Self {
            kind,
            ids: ids.into_iter().map(String::as_str).collect(),
        }
    }

    fn groups<M>(kind: &'static str, groups: &'a [Group<M>]) -> Self {
        Self::new(kind, groups.iter().map(|group| &group.id))
    }

    fn define(&mut self, id: &'a str, at: Arguments<'_>) -> Result {
        if id.is_empty() || !self.ids.insert(id) {
            return Err(invalid(
                at,
                format_args!("empty or duplicate {}", self.kind),
            ));
        }
        Ok(())
    }

    fn check(&self, id: &str, at: Arguments<'_>) -> Result {
        if self.ids.contains(id) {
            return Ok(());
        }
        Err(invalid(at, format_args!("unknown {} {id}", self.kind)))
    }
}

struct Known<'a> {
    providers: Ids<'a>,
    credentials: Ids<'a>,
    pools: Ids<'a>,
    products: Ids<'a>,
    rewrites: Ids<'a>,
    user_groups: Ids<'a>,
    provider_groups: Ids<'a>,
    product_groups: Ids<'a>,
    upstream_groups: Ids<'a>,
}

pub(super) fn references(document: &Document) -> Result {
    let known = Known::new(document)?;
    known.strategy(&document.default_strategy, format_args!("default_strategy"))?;
    for (id, policy) in &document.strategies {
        known.strategy(policy, format_args!("strategies.{id}"))?;
    }
    for (i, rule) in document.rewrites.iter().enumerate() {
        known.rewrite(rule, format_args!("rewrites.{i}"))?;
    }
    known.rule_sets(document)?;
    model_routes(document)?;
    known.access(&document.accounting)?;
    known.selections(document)?;
    limits(&document.accounting)
}

fn model_routes(document: &Document) -> Result {
    for provider in &document.providers {
        for (product, route) in &provider.model_routes {
            let at = format!("providers.{}.model_routes.{product}", provider.id);
            let first = provider
                .models
                .get(product)
                .ok_or_else(|| invalid(&at, "not a public model of this provider"))?;
            let mut natives = Ids::new("native model", [first]);
            for (i, other) in route.alternatives.iter().enumerate() {
                natives.define(&other.model, format_args!("{at}.alternatives.{i}.model"))?;
            }
        }
    }
    Ok(())
}

impl<'a> Known<'a> {
    fn new(document: &'a Document) -> Result<Self> {
        let providers = &document.providers;
        let groups = &document.accounting.rules.groups;
        let names = document.rewrites.iter().map(|rule| match rule {
            rewrite::Rule::Request { name, .. } | rewrite::Rule::Response { name, .. } => name,
        });
        let mut known = Self {
            providers: Ids::new("provider", []),
            credentials: Ids::new("credential", []),
            pools: Ids::new("pool", providers.iter().map(|p| &p.pool)),
            products: Ids::new(
                "public model",
                providers.iter().flat_map(|p| p.models.keys()),
            ),
            rewrites: Ids::new("rewrite", names),
            user_groups: Ids::groups("user group", &groups.users),
            provider_groups: Ids::groups("provider group", &groups.providers),
            product_groups: Ids::groups("public model group", &groups.public_models),
            upstream_groups: Ids::groups("upstream model group", &groups.upstream_models),
        };
        for (i, provider) in providers.iter().enumerate() {
            known
                .providers
                .define(&provider.id, format_args!("providers.{i}.id"))?;
            for (j, credential) in provider.credentials.iter().enumerate() {
                known.credentials.define(
                    &credential.id,
                    format_args!("providers.{i}.credentials.{j}.id"),
                )?;
            }
        }
        Ok(known)
    }

    fn strategy(&self, policy: &Policy, at: Arguments<'_>) -> Result {
        policy
            .validate_expressions()
            .map_err(|e| invalid(format_args!("{at}.{}", e.field), e.reason))?;
        for (i, rule) in policy.rules.iter().enumerate() {
            self.expression(&rule.when, format_args!("{at}.rules.{i}.when"))?;
            self.targets(&rule.strategy, format_args!("{at}.rules.{i}.strategy"))?;
        }
        self.targets(&policy.default, format_args!("{at}.default"))
    }

    fn targets(&self, strategy: &Strategy, at: Arguments<'_>) -> Result {
        for pool in &strategy.pools {
            self.pools.check(pool, format_args!("{at}.pools"))?;
        }
        for (name, selection) in [
            ("providers", &strategy.providers),
            ("credentials", &strategy.credentials),
        ] {
            if let Some(filter) = &selection.filter {
                self.expression(filter, format_args!("{at}.{name}.filter"))?;
            }
            for (i, Order::Asc(key) | Order::Desc(key)) in selection.order.iter().enumerate() {
                self.expression(key, format_args!("{at}.{name}.order.{i}"))?;
            }
        }
        Ok(())
    }

    fn rewrite(&self, rule: &rewrite::Rule, at: Arguments<'_>) -> Result {
        let (rewrite::Rule::Request { request: edit, .. }
        | rewrite::Rule::Response { response: edit, .. }) = rule;
        if let Some(when) = &edit.when {
            self.expression(when, format_args!("{at}.when"))?;
        }
        match &edit.action {
            Action::SetFrom(key) | Action::Restore(key) => {
                self.record(key, format_args!("{at}.action"))
            }
            _ => Ok(()),
        }
    }

    fn rule_sets(&self, document: &Document) -> Result {
        let mut sets = Ids::new("rule set", []);
        for (i, set) in document.rule_sets.iter().enumerate() {
            sets.define(&set.id, format_args!("rule_sets.{i}.id"))?;
            if set.name.trim().is_empty() {
                return Err(invalid(
                    format_args!("rule_sets.{i}.name"),
                    "expected a name",
                ));
            }
            let mut chosen = Ids::new("rewrite", []);
            for name in &set.rewrites {
                self.rewrites
                    .check(name, format_args!("rule_sets.{i}.rewrites"))?;
                chosen.define(name, format_args!("rule_sets.{i}.rewrites"))?;
            }
        }
        for (provider, bindings) in &document.provider_rule_sets {
            self.providers
                .check(provider, format_args!("provider_rule_sets.{provider}"))?;
            let mut bound = Ids::new("rule set", []);
            for (i, binding) in bindings.iter().enumerate() {
                let at = format!("provider_rule_sets.{provider}.{i}.rule_set");
                sets.check(&binding.rule_set, format_args!("{at}"))?;
                bound.define(&binding.rule_set, format_args!("{at}"))?;
            }
        }
        Ok(())
    }

    /// Visit the fields only. Their types were checked by the owner.
    fn expression(&self, expression: &Expression, at: Arguments<'_>) -> Result {
        let mut result = Ok(());
        let _ = expression.validate(expression::Kind::Dynamic, |name| {
            if result.is_ok() {
                result = self.field(name, at);
            }
            Some(expression::Kind::Dynamic)
        });
        result
    }

    fn field(&self, name: &str, at: Arguments<'_>) -> Result {
        let (scope, key) = name.split_once('.').unwrap_or((name, ""));
        if let "changed" | "original" | "vars" = scope {
            return self.record(key, at);
        }
        if let "request" | "response" = scope
            && let Some(header) = key.strip_prefix("headers.")
            && observability::is_secret_parameter(header)
        {
            return Err(invalid(
                at,
                format_args!("{name} can hold a secret, so conditions cannot read it"),
            ));
        }
        let groups = match scope {
            "caller" => &self.user_groups,
            "model" => &self.product_groups,
            "provider" => &self.provider_groups,
            "upstream" => &self.upstream_groups,
            _ => return Ok(()),
        };
        key.strip_prefix("groups.")
            .map_or(Ok(()), |id| groups.check(id, at))
    }

    /// A record of another step carries the step's name in front.
    fn record(&self, key: &str, at: Arguments<'_>) -> Result {
        let name = key.split_once('.').map_or(key, |(_, name)| name);
        self.rewrites.check(name, at)
    }

    fn access(&self, config: &accounting::Config) -> Result {
        let rules = &config.rules;
        for (i, group) in rules.groups.providers.iter().enumerate() {
            for member in &group.members {
                if let ProviderMember::Id(id) = member {
                    self.providers
                        .check(id, format_args!("accounting.rules.groups.providers.{i}"))?;
                }
            }
        }
        for (i, group) in rules.groups.public_models.iter().enumerate() {
            for member in &group.members {
                if let ModelMember::Id(id) = member {
                    self.products.check(
                        id,
                        format_args!("accounting.rules.groups.public_models.{i}"),
                    )?;
                }
            }
        }
        for (i, group) in rules.groups.upstream_models.iter().enumerate() {
            for member in &group.members {
                self.providers.check(
                    &member.provider,
                    format_args!("accounting.rules.groups.upstream_models.{i}"),
                )?;
            }
        }
        let visibility = &rules.visibility;
        for (name, ids, audiences) in [
            ("public_models", &self.products, &visibility.public_models),
            ("providers", &self.providers, &visibility.providers),
            ("credentials", &self.credentials, &visibility.credentials),
        ] {
            for id in audiences.keys() {
                ids.check(id, format_args!("accounting.rules.visibility.{name}"))?;
            }
        }
        for (id, policy) in &config.credentials {
            self.credentials
                .check(id, format_args!("accounting.credentials"))?;
            if policy.account.as_deref().is_some_and(|account| {
                account.is_empty()
                    || account.trim() != account
                    || account.chars().count() > 128
                    || account.contains(char::is_control)
            }) {
                return Err(invalid(
                    format_args!("accounting.credentials.{id}.account"),
                    "expected 1 to 128 characters without surrounding spaces",
                ));
            }
        }
        for (id, ceiling) in &rules.ceilings {
            self.condition(
                &ceiling.when,
                format_args!("accounting.rules.ceilings.{id}.when"),
            )?;
        }
        for (i, item) in rules.delegations.iter().enumerate() {
            self.condition(
                &item.when,
                format_args!("accounting.rules.delegations.{i}.when"),
            )?;
        }
        self.conditions("permissions", &rules.permissions)?;
        self.conditions("strategies", &rules.strategies)?;
        self.conditions("rewrites", &rules.rewrites)?;
        self.conditions("sell", &rules.sell)?;
        self.conditions("cost", &rules.cost)?;
        self.conditions("limits", &rules.limits)
    }

    fn conditions<T>(&self, list: &str, rules: &[Rule<T>]) -> Result {
        for (i, rule) in active(rules) {
            self.condition(&rule.when, format_args!("accounting.rules.{list}.{i}.when"))?;
        }
        Ok(())
    }

    fn condition(&self, when: &Condition, at: Arguments<'_>) -> Result {
        for id in named(&when.providers) {
            self.providers.check(id, format_args!("{at}.providers"))?;
        }
        for id in named(&when.public_models) {
            self.products
                .check(id, format_args!("{at}.public_models"))?;
        }
        for model in named(&when.upstream_models) {
            self.providers
                .check(&model.provider, format_args!("{at}.upstream_models"))?;
        }
        for id in when.credentials.iter().flatten() {
            self.credentials
                .check(id, format_args!("{at}.credentials"))?;
        }
        Ok(())
    }

    /// What the rules select must exist by the time a request matches them.
    fn selections(&self, document: &Document) -> Result {
        let rules = &document.accounting.rules;
        let strategies = Ids::new("strategy", document.strategies.keys());
        let plans = Ids::new(
            "price plan",
            document.accounting.plans.iter().map(|p| &p.id),
        );
        for (org, offer) in &document.offers {
            fn anchor<T>(rules: &[Rule<T>], before: Option<&str>) -> bool {
                before.is_none_or(|id| rules.iter().any(|r| r.id == id && r.managed_by.is_none()))
            }
            if !anchor(&rules.sell, offer.before_sell.as_deref())
                || !anchor(&rules.strategies, offer.before_strategy.as_deref())
                || !anchor(&rules.rewrites, offer.before_rewrite.as_deref())
            {
                return Err(invalid(
                    format_args!("offers.{org}"),
                    "unknown platform rule for insertion",
                ));
            }
            for (kind, values, index) in [
                ("sell", &offer.sell, &plans),
                ("strategies", &offer.strategies, &strategies),
                ("rewrites", &offer.rewrites, &self.rewrites),
            ] {
                for id in values {
                    index.check(id, format_args!("offers.{org}.{kind}"))?;
                }
            }
        }
        for (list, rules, ids) in [
            ("strategies", &rules.strategies, &strategies),
            ("sell", &rules.sell, &plans),
            ("cost", &rules.cost, &plans),
        ] {
            for (i, rule) in active(rules) {
                ids.check(&rule.then, format_args!("accounting.rules.{list}.{i}.then"))?;
            }
        }
        for (i, rule) in active(&rules.rewrites) {
            for name in &rule.then {
                self.rewrites
                    .check(name, format_args!("accounting.rules.rewrites.{i}.then"))?;
            }
        }
        Ok(())
    }
}

fn active<T>(rules: &[Rule<T>]) -> impl Iterator<Item = (usize, &Rule<T>)> {
    rules.iter().enumerate().filter(|(_, rule)| !rule.disabled)
}

fn named<T>(selector: &Selector<T>) -> impl Iterator<Item = &T> {
    let included = selector.ids.iter().flatten();
    included.chain(&selector.exclude.ids)
}

/// Reject limits that would refuse every request they apply to. A missing
/// constraint is reported by the accounting compiler.
fn limits(config: &accounting::Config) -> Result {
    let rules = &config.rules;
    for (i, rule) in active(&rules.limits) {
        let Some(Constraint { scope, kind }) = config.constraints.get(&rule.id) else {
            continue;
        };
        let bound = match scope {
            quota::Scope::Personal => rule.when.scope == Scope::Personal,
            quota::Scope::Organization | quota::Scope::Member => {
                rule.managed_by.is_some() || matches!(rule.when.scope, Scope::Only(_))
            }
            _ => true,
        };
        if !bound {
            return Err(invalid(
                format_args!("accounting.rules.limits.{i}.when.scope"),
                "must only match callers the constraint can count",
            ));
        }
        if let Kind::Budget {
            measure: Measure::Money(currency),
            enforcement: Enforcement::Soft | Enforcement::Strict,
            ..
        } = kind
        {
            let used = currencies(
                config,
                match rule.then {
                    Side::Caller => &rules.sell,
                    Side::Upstream => &rules.cost,
                },
            );
            if !used.is_empty() && !used.contains(currency.as_str()) {
                return Err(invalid(
                    format_args!("accounting.constraints.{}.kind.budget.measure", rule.id),
                    format_args!("no selected price plan charges {currency}"),
                ));
            }
        }
    }
    Ok(())
}

fn currencies<'a>(config: &'a accounting::Config, rules: &[Rule<String>]) -> HashSet<&'a str> {
    let mut found = HashSet::new();
    for (_, rule) in active(rules) {
        for plan in config.plans.iter().filter(|plan| plan.id == rule.then) {
            match &plan.terms {
                Plan::Free | Plan::StatisticsOnly => {}
                Plan::PerRequest(money) => {
                    found.insert(money.currency.as_str());
                }
                Plan::Resale { currency, .. } => {
                    found.insert(currency);
                }
                Plan::Book { book, .. } => {
                    let books = config.books.iter().filter(|edition| edition.id == *book);
                    found.extend(books.map(|edition| edition.terms.currency.as_str()));
                }
            }
        }
    }
    found
}
