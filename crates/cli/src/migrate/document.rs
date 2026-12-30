//! Providers, access rules, limits and prices of a v4 instance.
use super::{
    accounts, prices,
    report::Report,
    source::{
        ATOMS, ApiKey, ConnectionProfile, Credential, OperationEndpoint, OperationRule, Permission,
        PriceRate, PriceRule, PriceTier, Provider, ProviderModel, ProviderRuleSet, Quota,
        RateLimit, RewriteRule, RewriteRuleSet, Route, RouteMember, Settings, Source, Team,
        UsedModel,
    },
};
use crate::{Result, bootstrap, config::Config};
use gproxy::{
    billing::{
        policy::{
            Audience, Ceiling, Condition, Effect, Group, ModelMember, Permission as Access, Rule,
            Scope, Selector, Side, UpstreamMember, UpstreamModel,
        },
        pricing::{Book, Card, MixedCache, Named, Price, Tariff},
        quota,
    },
    config::{self, Document, ProviderTimeouts},
    engine::{
        accounting::{Constraint, Kind, Window},
        routing::{self, ModelAlternative, ModelRoute},
    },
    metering::Metric,
    scheduler,
    store::{
        Facts,
        ledger::{Enforcement, Measure},
        supply::CredentialPolicy,
    },
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU32, NonZeroU64},
};

/// Owners of the quotas that limit supply. All others limit callers.
const CREDENTIAL: &str = "credential";
const PROVIDER: &str = "provider";
/// A crashed instance frees its concurrency permits after this long.
const PERMIT_SECS: NonZeroU32 = NonZeroU32::new(120).unwrap();

/// Everything the configuration is made of.
pub struct Data {
    pub settings: Settings,
    pub connection_profiles: Vec<ConnectionProfile>,
    pub providers: Vec<Provider>,
    pub credentials: Vec<Credential>,
    pub provider_models: Vec<ProviderModel>,
    pub used_models: Vec<UsedModel>,
    pub routes: Vec<Route>,
    pub route_members: Vec<RouteMember>,
    pub operation_rules: Vec<OperationRule>,
    pub operation_endpoints: Vec<OperationEndpoint>,
    pub rewrite_rule_sets: Vec<RewriteRuleSet>,
    /// In execution order, like the sets of a provider.
    pub rewrite_rules: Vec<RewriteRule>,
    pub provider_rule_sets: Vec<ProviderRuleSet>,
    pub permissions: Vec<Permission>,
    pub rate_limits: Vec<RateLimit>,
    pub quotas: Vec<Quota>,
    pub price_rules: Vec<PriceRule>,
    pub price_rates: Vec<PriceRate>,
    pub price_tiers: Vec<PriceTier>,
}

impl Data {
    pub async fn read(source: &Source) -> Result<Self> {
        Ok(Self {
            settings: source.one("SELECT * FROM settings WHERE id = 1").await?,
            connection_profiles: source
                .all("SELECT * FROM connection_profiles ORDER BY id")
                .await?,
            providers: source.all("SELECT * FROM providers ORDER BY name").await?,
            credentials: source.all("SELECT * FROM credentials ORDER BY id").await?,
            provider_models: source
                .all("SELECT * FROM provider_models ORDER BY id")
                .await?,
            used_models: source
                .all(
                    "SELECT DISTINCT provider_id, model FROM usage_records \
                     WHERE provider_id IS NOT NULL AND model <> '' \
                     AND COALESCE(state, 'completed') = 'completed' ORDER BY model",
                )
                .await?,
            routes: source.all("SELECT * FROM routes ORDER BY name").await?,
            route_members: source
                .all("SELECT * FROM route_members ORDER BY tier, weight DESC, id")
                .await?,
            operation_rules: source
                .all("SELECT * FROM operation_rules ORDER BY id")
                .await?,
            operation_endpoints: source
                .all("SELECT * FROM operation_endpoints ORDER BY id")
                .await?,
            rewrite_rule_sets: source
                .all("SELECT * FROM rewrite_rule_sets ORDER BY name")
                .await?,
            rewrite_rules: source
                .all("SELECT * FROM rewrite_rules ORDER BY sort_order, id")
                .await?,
            provider_rule_sets: source
                .all("SELECT * FROM provider_rewrite_rule_sets ORDER BY sort_order, id")
                .await?,
            permissions: source
                .all("SELECT * FROM permissions ORDER BY priority DESC, id")
                .await?,
            rate_limits: source.all("SELECT * FROM rate_limits ORDER BY id").await?,
            quotas: source.all("SELECT * FROM quotas ORDER BY id").await?,
            price_rules: source
                .all("SELECT * FROM price_rules ORDER BY provider_id IS NULL, priority, id")
                .await?,
            price_rates: source
                .all("SELECT * FROM price_rates ORDER BY priority, id")
                .await?,
            price_tiers: source
                .all("SELECT * FROM price_tiers ORDER BY priority, id")
                .await?,
        })
    }
}

/// `*` and `?` over the whole name.
pub fn glob(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(c) if *c == '?' || *c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match &mut star {
                Some((at, from)) => {
                    *from += 1;
                    (p, n) = (*at + 1, *from);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

pub fn matches_all(pattern: &str) -> bool {
    pattern.trim().chars().all(|c| c == '*')
}

fn only(ids: impl IntoIterator<Item = String>) -> Selector {
    Selector {
        ids: Some(ids.into_iter().collect()),
        ..Default::default()
    }
}

fn rule<T>(id: String, when: Condition, then: T) -> Rule<T> {
    Rule {
        id,
        managed_by: None,
        disabled: false,
        when,
        then,
    }
}

/// v5 does not tell streaming from buffered generation and names an
/// interaction separately.
const GENERATION: [&str; 2] = ["generate_content", "stream_generate_content"];

pub fn operation(v4: &str) -> &str {
    match v4 {
        "stream_generate_content" => "generate_content",
        "batch_create_embedding" => "batch_embed_contents",
        "create_file" => "upload_file",
        other => other,
    }
}

fn operations(v4: Option<&str>) -> Option<Vec<String>> {
    v4.map(|name| {
        if GENERATION.contains(&name) {
            vec!["generate_content".into(), "create_interaction".into()]
        } else {
            vec![operation(name).to_owned()]
        }
    })
}

fn other_mode(v4: Option<&str>) -> Option<&'static str> {
    let index = GENERATION.iter().position(|name| Some(*name) == v4)?;
    Some(GENERATION[1 - index])
}

/// v4 ignored case and surrounding space. None for the rows it skipped.
fn effect(row: &Permission) -> Option<Effect> {
    match row.action.trim().to_ascii_lowercase().as_str() {
        "allow" => Some(Effect::Allow),
        "deny" => Some(Effect::Deny),
        _ => None,
    }
}

/// None for every operation.
fn permitted_operation(row: &Permission) -> Option<String> {
    let name = row.operation.as_deref()?.trim();
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

fn seconds(ms: i64) -> Option<NonZeroU32> {
    NonZeroU32::new(u32::try_from((ms + 999) / 1000).ok()?)
}

/// A v4 provider replaced the global timeout, a v5 one can only shorten it. The
/// longest becomes the global one, and the others are kept as caps.
fn caps(global: &mut NonZeroU32, own: Vec<Option<NonZeroU32>>) -> Vec<Option<NonZeroU32>> {
    let old = *global;
    let longest = own.iter().flatten().copied().fold(old, Ord::max);
    *global = longest;
    own.into_iter()
        .map(|own| Some(own.unwrap_or(old)).filter(|cap| *cap < longest))
        .collect()
}

fn enabled_or(report: &mut Report, table: &str, enabled: bool) -> bool {
    if !enabled {
        report.skipped(table, "disabled in v4");
    }
    enabled
}

/// A member of a v4 route as v5 schedules it.
struct Member<'a> {
    provider: &'a str,
    model: &'a str,
    tier: u32,
    weight: Option<u64>,
}

/// Best first, and whether some were repeated. The source is ordered by tier,
/// descending weight and ID, like the candidates of v4.
fn members<'a>(data: &'a Data, route: &Route) -> (Vec<Member<'a>>, bool) {
    let mut members: Vec<Member<'a>> = Vec::new();
    let mut repeated = false;
    for row in &data.route_members {
        if !row.enabled
            || row.route_id != route.id
            || !data.providers.iter().any(|p| p.id == row.provider_id)
        {
            continue;
        }
        let tier = u32::try_from(row.tier).unwrap_or_default();
        let weight = u64::try_from(row.weight).unwrap_or_default();
        let known = members
            .iter_mut()
            .find(|m| m.provider == row.provider_id && m.model == row.upstream_model);
        if let Some(known) = known {
            repeated = true;
            if known.tier == tier {
                known.weight = known.weight.map(|own| own + weight);
            }
            continue;
        }
        members.push(Member {
            provider: &row.provider_id,
            model: &row.upstream_model,
            tier,
            weight: Some(weight),
        });
    }
    let weighted = route.strategy == "weighted"
        && members
            .windows(2)
            .any(|pair| pair[0].weight != pair[1].weight);
    let lowest = members.first().map_or(0, |member| member.tier);
    for (rank, member) in members.iter_mut().enumerate() {
        // Failover tried one member after the other, even within a tier.
        member.tier = match route.strategy.as_str() {
            "failover" => rank as u32,
            _ => member.tier - lowest,
        };
        member.weight = member.weight.filter(|_| weighted);
    }
    (members, repeated)
}

/// Joined parts, as few as the limits on the size of an expression allow.
fn split(parts: Vec<String>, separator: &str) -> Vec<String> {
    let mut all: Vec<(usize, String)> = Vec::new();
    for part in parts {
        match all.last_mut() {
            Some((count, joined)) if *count < 30 && joined.len() + part.len() < 4000 => {
                *count += 1;
                joined.push_str(separator);
                joined.push_str(&part);
            }
            _ => all.push((1, part)),
        }
    }
    all.into_iter().map(|(_, joined)| joined).collect()
}

/// The ID of the group with these members.
fn member_group<M: PartialEq>(
    groups: &mut Vec<Group<M>>,
    prefix: &str,
    name: &str,
    members: Vec<M>,
) -> String {
    if let Some(known) = groups.iter().find(|group| group.members == members) {
        return known.id.clone();
    }
    let id = format!("{prefix}_{}", groups.len() + 1);
    groups.push(Group {
        id: id.clone(),
        name: name.to_owned(),
        description: String::new(),
        members,
    });
    id
}

/// The configuration under construction.
pub struct Builder<'a> {
    data: &'a Data,
    keys: &'a [ApiKey],
    teams: &'a [Team],
    /// The source is an export, which has no users and no permissions.
    pub exported: bool,
    pub document: Document,
}

impl<'a> Builder<'a> {
    pub fn new(
        data: &'a Data,
        keys: &'a [ApiKey],
        teams: &'a [Team],
        config: &Config,
        exported: bool,
    ) -> Self {
        Self {
            data,
            keys,
            teams,
            exported,
            document: bootstrap::document(config),
        }
    }

    pub fn build(&mut self, report: &mut Report) -> Result<()> {
        self.settings(report);
        self.providers(report);
        self.timeouts(report);
        self.routes(report)?;
        self.permissions(report);
        self.rate_limits(report);
        self.quotas(report);
        self.prices(report)
    }

    fn settings(&mut self, report: &mut Report) {
        let settings = &self.data.settings;
        let execution = &mut self.document.execution;
        if let Some(value) = seconds(settings.request_timeout_ms) {
            execution.deadline_secs = value;
        }
        if let Some(value) = seconds(settings.stream_idle_timeout_ms) {
            execution.stream_idle_secs = value;
        }
        if let Some(value) = u32::try_from(settings.max_attempts)
            .ok()
            .and_then(NonZeroU32::new)
        {
            execution.attempts = value;
        }
        let bytes = |value: Option<i64>| value.and_then(|n| u32::try_from(n).ok());
        if let Some(value) = bytes(settings.max_request_body_bytes).and_then(NonZeroU32::new) {
            execution.document_limit = value;
        }
        let large = |value: Option<i64>| {
            let value = u64::try_from(value?).ok()?;
            NonZeroU32::new(value.min(u32::MAX.into()) as u32)
        };
        if let Some(value) = large(settings.max_upload_body_bytes) {
            execution.upload_limit = value;
        }
        if let Some(value) = large(settings.max_response_body_bytes) {
            execution.response_limit = value;
        }
        let framed = settings
            .max_stream_event_bytes
            .max(settings.max_ws_frame_bytes);
        if let Some(value) = bytes(framed).and_then(NonZeroU32::new) {
            execution.event_limit = value;
        }
        self.document.capture.downstream.metadata = settings.enable_downstream_log;
        self.document.capture.upstream.metadata = settings.enable_upstream_log;
        self.document.capture.downstream.body = settings.enable_downstream_log_body;
        self.document.capture.upstream.body = settings.enable_upstream_log_body;
        self.document.retention.records_secs = settings
            .retention_days
            .and_then(|n| u64::try_from(n).ok())
            .map(|days| days * 86400);
        self.document.retention.usage_secs = settings
            .usage_retention_days
            .and_then(|n| u64::try_from(n).ok())
            .map(|days| days * 86400);
        report.migrated("settings");
    }

    fn timeouts(&mut self, report: &mut Report) {
        let execution = &mut self.document.execution;
        let global = (execution.deadline_secs, execution.stream_idle_secs);
        let own = |ms: fn(&Provider) -> Option<i64>| {
            let rows = self.data.providers.iter();
            rows.map(|row| ms(row).and_then(seconds)).collect()
        };
        let deadlines = caps(&mut execution.deadline_secs, own(|p| p.request_timeout_ms));
        let idle = caps(
            &mut execution.stream_idle_secs,
            own(|p| p.stream_idle_timeout_ms),
        );
        if global != (execution.deadline_secs, execution.stream_idle_secs) {
            report.warn(
                "settings: a provider had longer timeouts than the global ones, which v5 does not \
                 allow. The global ones are raised, and every other provider has the old ones as \
                 its own. Set them on new providers too",
            );
        }
        let caps = deadlines.into_iter().zip(idle);
        for (provider, (deadline_secs, stream_idle_secs)) in
            self.document.providers.iter_mut().zip(caps)
        {
            let timeouts = ProviderTimeouts {
                deadline_secs,
                stream_idle_secs,
                attempts: None,
            };
            provider.timeouts = Some(timeouts).filter(|t| *t != Default::default());
        }
    }

    fn providers(&mut self, report: &mut Report) {
        let data = self.data;
        let routes: Vec<_> = data
            .routes
            .iter()
            .filter(|route| route.enabled)
            .map(|route| (route, members(data, route).0))
            .collect();
        for provider in &data.providers {
            let name = &provider.name;
            let mut models = BTreeMap::new();
            for model in data
                .provider_models
                .iter()
                .filter(|m| m.provider_id == provider.id)
            {
                if !enabled_or(report, "provider_models", model.enabled) {
                    continue;
                }
                let metadata: Value = serde_json::from_str(&model.metadata).unwrap_or_default();
                // Rewrite rules tell the variants of a model apart.
                let variants = metadata["variants"].as_array().into_iter().flatten();
                let base = (metadata["expose_base"] != false).then_some(&*model.upstream_name);
                for public in variants.filter_map(Value::as_str).chain(base) {
                    models.insert(format!("{name}/{public}"), model.upstream_name.clone());
                }
                report.migrated("provider_models");
            }
            // v4 also accepted names it had never been told about.
            let listed = |used: &UsedModel| {
                data.provider_models
                    .iter()
                    .any(|m| m.provider_id == provider.id && m.upstream_name == used.model)
            };
            for used in data
                .used_models
                .iter()
                .filter(|m| m.provider_id == provider.id)
            {
                if !listed(used) {
                    models.insert(format!("{name}/{}", used.model), used.model.clone());
                    report.warn(format!(
                        "model {name}/{}: not listed in v4 but used, so it is listed now",
                        used.model
                    ));
                }
            }
            let mut model_routes = BTreeMap::new();
            for (route, members) in &routes {
                // v4 looked for a route first, whatever a provider called the model.
                models.remove(&route.name);
                let mut own = members.iter().filter(|m| m.provider == provider.id);
                let Some(first) = own.next() else { continue };
                models.insert(route.name.clone(), first.model.to_owned());
                let settings = ModelRoute {
                    tier: first.tier,
                    weight: first.weight,
                    alternatives: own
                        .map(|other| ModelAlternative {
                            model: other.model.to_owned(),
                            tier: other.tier,
                            weight: other.weight,
                        })
                        .collect(),
                };
                if settings != ModelRoute::default() {
                    model_routes.insert(route.name.clone(), settings);
                }
            }

            let shown = provider
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|shown| !shown.is_empty())
                .unwrap_or(name);
            let mut labels = BTreeSet::new();
            let credentials: Vec<_> = data
                .credentials
                .iter()
                .filter(|credential| credential.provider_id == provider.id)
                .map(|credential| routing::Credential {
                    id: credential.id.clone(),
                    label: {
                        let own = credential.label.as_deref().map(str::trim);
                        let own = own.filter(|label| !label.is_empty());
                        let label = own.map_or_else(
                            || free(shown, |label| labels.contains(label)),
                            str::to_owned,
                        );
                        labels.insert(label.clone());
                        Some(label)
                    },
                    owner: owner(credential),
                    weight: None,
                    slots: None,
                    network: None,
                })
                .collect();
            let mut enabled = provider.enabled;
            if enabled && credentials.is_empty() {
                enabled = false;
                report.warn(format!("provider {name}: disabled, it has no credentials"));
            }
            let locked = |c: &Credential| c.provider_id == provider.id && c.secret.is_empty();
            if enabled && data.credentials.iter().any(locked) {
                enabled = false;
                report.warn(format!(
                    "provider {name}: disabled until its credentials have secrets"
                ));
            }
            report.providers.insert(provider.id.clone(), name.clone());
            report.migrated("providers");
            self.document.providers.push(config::Provider {
                id: provider.id.clone(),
                name: shown.to_owned(),
                enabled,
                channel: provider.channel.clone(),
                weight: None,
                // Both are read with the other channel settings.
                credential_strategy: None,
                forward_thinking: true,
                sync_models: false,
                credentials,
                models,
                model_routes,
                operation_routes: Default::default(),
                // Both are set once all providers are known.
                network: None,
                timeouts: None,
                profile: Some(provider.id.clone()),
            });
        }
        self.credentials(&self.data.credentials, report);
    }

    /// Who may use credentials, and which of them are off.
    pub fn credentials<'c>(
        &mut self,
        rows: impl IntoIterator<Item = &'c Credential>,
        report: &mut Report,
    ) {
        for credential in rows {
            let id = &credential.id;
            if credential.status != "active" || !credential.enabled {
                let policy = CredentialPolicy {
                    disabled: true,
                    ..Default::default()
                };
                self.document
                    .accounting
                    .credentials
                    .insert(id.clone(), policy);
                report.warn(format!(
                    "credential {id}: imported as disabled, as it was in v4"
                ));
            }
            let mut credentials = self.document.providers.iter().flat_map(|p| &p.credentials);
            if credentials.any(|entry| entry.id == *id && entry.owner.is_some()) {
                continue;
            }
            let audience = if let Some(user) = &credential.user_id {
                Audience {
                    scope: Scope::Any,
                    users: only([user.clone()]),
                }
            } else if let Some(team) = &credential.team_id {
                match self.teams.iter().position(|t| t.id == *team) {
                    Some(index) => Audience {
                        scope: Scope::Only(vec![self.teams[index].organization_id.clone()]),
                        users: Selector {
                            groups: Some(vec![team_group(index)]),
                            ..Default::default()
                        },
                    },
                    None => Audience {
                        scope: Scope::Any,
                        users: only([]),
                    },
                }
            } else if let Some(organization) = &credential.organization_id {
                Audience {
                    scope: Scope::Only(vec![organization.clone()]),
                    ..Default::default()
                }
            } else {
                continue;
            };
            let visibility = &mut self.document.accounting.rules.visibility;
            visibility.credentials.insert(id.clone(), audience);
        }
    }

    /// v4 administrators managed the instance and could call every model
    /// without a rule.
    pub fn administrators(&mut self, users: Vec<String>) {
        let rules = &mut self.document.accounting.rules;
        for rule in &mut rules.management {
            if let Some(ids) = rule.when.users.ids.as_mut() {
                ids.extend(users.iter().filter(|id| *id != bootstrap::ADMIN).cloned());
            }
        }
        if !self.exported {
            let mut ids = users;
            ids.retain(|id| id != bootstrap::ADMIN);
            ids.push(bootstrap::ADMIN.to_owned());
            let when = Condition {
                users: only(ids),
                ..Default::default()
            };
            let first = self.data.permissions.len() as i32 + 1;
            let allow = Access {
                effect: Effect::Allow,
                priority: first,
            };
            rules
                .permissions
                .insert(0, rule("v4-administrators".into(), when, allow));
        }
        if self.keys.iter().any(|key| key.management) {
            let ceiling = Ceiling {
                when: Condition::default(),
                management: bootstrap::ACTIONS.to_vec(),
            };
            rules.ceilings.insert(accounts::MANAGEMENT.into(), ceiling);
        }
    }

    /// Team members share a group, which the credentials of the team name.
    pub fn team_groups(&mut self, members: &[BTreeSet<String>]) {
        let groups = &mut self.document.accounting.rules.groups.users;
        for (index, (team, members)) in self.teams.iter().zip(members).enumerate() {
            groups.push(Group {
                id: team_group(index),
                name: team.name.clone(),
                description: format!("v4 team {}", team.id),
                members: members.iter().cloned().collect(),
            });
        }
    }

    /// Tiers and weights are part of the providers.
    fn routes(&mut self, report: &mut Report) -> Result<()> {
        let data = self.data;
        let mut own: BTreeMap<_, Vec<String>> = BTreeMap::new();
        for route in &data.routes {
            if !enabled_or(report, "routes", route.enabled) {
                continue;
            }
            report.migrated("routes");
            let name = &route.name;
            let (members, repeated) = members(data, route);
            if repeated {
                report.warn(format!(
                    "route {name}: a provider had the same model more than once. The first one is \
                     kept, with the weights of its tier added up"
                ));
            }
            let mut tiers = BTreeSet::new();
            let shared = !members.iter().all(|member| tiers.insert(member.tier));
            let attempts = u32::try_from(route.max_attempts.max(1))
                .ok()
                .and_then(NonZeroU32::new)
                .filter(|own| *own < self.document.execution.attempts);
            let prefer_session = (shared && !route.session_affinity).then_some(false);
            if prefer_session.is_some() || attempts.is_some() {
                own.entry((prefer_session, attempts))
                    .or_default()
                    .push(format!("request.model == {}", serde_json::json!(name)));
            }
        }
        let own = own.into_iter().flat_map(|(settings, models)| {
            let rules = split(models, " || ").into_iter();
            rules.map(move |when| (settings, when))
        });
        for ((prefer_session, attempts), when) in own {
            self.document.scheduling.rules.push(scheduler::Rule {
                name: String::new(),
                disabled: false,
                when: Some(when.try_into()?),
                providers: Default::default(),
                credentials: Default::default(),
                prefer_session,
                on_capacity: None,
                on_failure: None,
                attempts,
            });
        }
        for member in &self.data.route_members {
            let route = self.data.routes.iter().find(|r| r.id == member.route_id);
            if !member.enabled || !route.is_some_and(|r| r.enabled) {
                report.skipped("route_members", "disabled in v4");
            } else {
                report.migrated("route_members");
            }
        }
        Ok(())
    }

    /// Public models whose name matches, including later ones.
    fn public_models(&mut self, pattern: &str, owner: &str, report: &mut Report) -> Selector {
        let pattern = pattern.trim();
        // Only these also cover requests without a model.
        if matches!(pattern, "" | "*") {
            return Selector::default();
        }
        let providers = &self.document.providers;
        let mut names = providers.iter().flat_map(|p| p.models.keys());
        if !names.any(|name| glob(pattern, name)) {
            report.warn(format!("{owner}: {pattern:?} matches no migrated model"));
        } else if !pattern.contains(['*', '?']) {
            return only([pattern.to_owned()]);
        }
        let prefix = pattern
            .strip_suffix('*')
            .filter(|p| !p.contains(['*', '?']));
        let member = match prefix {
            Some(prefix) => ModelMember::Prefix(prefix.to_owned()),
            None => ModelMember::Glob(pattern.to_owned()),
        };
        let groups = &mut self.document.accounting.rules.groups.public_models;
        let id = member_group(groups, "models", pattern, vec![member]);
        Selector {
            groups: Some(vec![id]),
            ..Default::default()
        }
    }

    /// v4 refused whatever no rule allowed, and so does v5. The rule of a fresh
    /// install that lets every user call must not be kept.
    fn permissions(&mut self, report: &mut Report) {
        if self.exported {
            let when = Condition {
                users: only([bootstrap::ADMIN.to_owned()]),
                ..Default::default()
            };
            let allow = Access {
                effect: Effect::Allow,
                priority: 0,
            };
            self.document.accounting.rules.permissions =
                vec![rule("admin-access".into(), when, allow)];
            return;
        }
        let mut access = Vec::new();
        let rows = &self.data.permissions;
        for (index, row) in rows.iter().enumerate() {
            let owner = format!("permission {}", row.id);
            let Some(effect) = effect(row) else {
                report.skipped("permissions", "unknown action, ignored by v4");
                continue;
            };
            let key = row.api_key_id.as_ref();
            if key.is_some_and(|id| !self.keys.iter().any(|k| k.id == *id && k.kind == "user")) {
                report.skipped("permissions", "its key is not imported");
                continue;
            }
            let operation = permitted_operation(row);
            let pattern = row.model_pattern.trim();
            if let Some(other) = other_mode(operation.as_deref()) {
                let twin = rows.iter().position(|twin| {
                    permitted_operation(twin).is_none_or(|op| op == other)
                        && twin.api_key_id == row.api_key_id
                        && twin.user_id == row.user_id
                        && twin.provider_id == row.provider_id
                        && twin.model_pattern.trim() == pattern
                        && self::effect(twin).as_ref() == Some(&effect)
                });
                let mode = operation.as_deref().unwrap_or_default();
                // Rules in between decided about one mode only.
                let split = twin.is_some_and(|twin| {
                    twin > index
                        && rows[index..twin]
                            .iter()
                            .any(|row| self::effect(row).is_some_and(|other| other != effect))
                });
                match (&effect, twin) {
                    (Effect::Allow, None) => {
                        report.skipped("permissions", "allowed only one of streaming and buffered");
                        report.warn(format!("{owner}: left out, v5 cannot allow only {mode}"));
                        continue;
                    }
                    // Both modes are allowed once the later rule is reached.
                    (Effect::Allow, Some(twin)) if twin > index => {
                        if split {
                            report.warn(format!(
                                "{owner}: allows {mode} only from the place of permission {} on, \
                                 and denials between the two now apply to it",
                                rows[twin].id
                            ));
                        }
                        report.migrated("permissions");
                        continue;
                    }
                    (Effect::Deny, twin) if twin.is_none() || split => {
                        report.warn(format!("{owner}: now denies streaming and buffered calls"));
                    }
                    _ => {}
                }
            }
            let when = Condition {
                users: row.user_id.clone().map(|id| only([id])).unwrap_or_default(),
                keys: key.map(|id| vec![id.clone()]),
                providers: row
                    .provider_id
                    .clone()
                    .map(|id| only([id]))
                    .unwrap_or_default(),
                public_models: self.public_models(pattern, &owner, report),
                operations: operations(operation.as_deref()),
                ..Default::default()
            };
            let access_rule = Access {
                effect,
                priority: (rows.len() - index) as i32,
            };
            access.push(rule(
                format!("v4-permission-{}", index + 1),
                when,
                access_rule,
            ));
            report.migrated("permissions");
        }
        self.document.accounting.rules.permissions = access;
    }

    fn limit(&mut self, id: String, when: Condition, scope: quota::Scope, kind: Kind) {
        let accounting = &mut self.document.accounting;
        accounting
            .rules
            .limits
            .push(rule(id.clone(), when, Side::Caller));
        accounting
            .constraints
            .insert(id, Constraint { scope, kind });
    }

    fn rate_limits(&mut self, report: &mut Report) {
        for row in &self.data.rate_limits {
            if !enabled_or(report, "rate_limits", row.enabled) {
                continue;
            }
            let owner = format!("rate limit {}", row.id);
            if row.period_seconds <= 0 {
                report.skipped("rate_limits", "invalid, ignored by v4");
                continue;
            }
            let scope = match row.scope.as_str() {
                "user" => quota::Scope::User,
                "key" => {
                    if row.api_key_id.is_none() {
                        report.warn(format!(
                            "{owner}: v4 counted calls without a key by user, v5 refuses them"
                        ));
                    }
                    quota::Scope::Key
                }
                _ => quota::Scope::Shared,
            };
            let maximum = u64::try_from(row.limit_value / ATOMS).unwrap_or(0);
            let seconds = u32::try_from(row.period_seconds)
                .ok()
                .and_then(NonZeroU32::new)
                .unwrap_or(NonZeroU32::MAX);
            let kind = if row.metric.eq_ignore_ascii_case("concurrency") {
                match u32::try_from(maximum).ok().and_then(NonZeroU32::new) {
                    Some(maximum) => Kind::Concurrent {
                        maximum,
                        ttl_secs: PERMIT_SECS,
                    },
                    None => Kind::Rate {
                        maximum,
                        seconds: NonZeroU32::MIN,
                    },
                }
            } else {
                Kind::Rate { maximum, seconds }
            };
            let pattern = row.model_pattern.as_deref().unwrap_or_default();
            let when = Condition {
                users: row.user_id.clone().map(|id| only([id])).unwrap_or_default(),
                keys: row.api_key_id.clone().map(|id| vec![id]),
                public_models: self.public_models(pattern, &owner, report),
                ..Default::default()
            };
            self.limit(format!("v4-rate-{}", row.id), when, scope, kind);
            report.migrated("rate_limits");
        }
    }

    fn quotas(&mut self, report: &mut Report) {
        for row in &self.data.quotas {
            if !enabled_or(report, "quotas", row.enabled) {
                continue;
            }
            let owner = format!("quota {}", row.id);
            if matches!(row.owner_kind.as_str(), CREDENTIAL | PROVIDER) {
                self.supply_limit(row, &owner, report);
                continue;
            }
            let Some(period) = period(row) else {
                report.skipped("quotas", "invalid, ignored by v4");
                continue;
            };
            let id = &row.owner_id;
            let organization_keys = |id: &str, team: Option<&str>| -> Vec<String> {
                let keys = self.keys.iter().filter(|key| match team {
                    Some(team) => key.team_id.as_deref() == Some(team),
                    None => key.organization_id.as_deref() == Some(id),
                });
                keys.map(|key| key.id.clone()).collect()
            };
            let mut when = Condition::default();
            let scope = match row.owner_kind.trim() {
                "user" => {
                    when.users = only([id.clone()]);
                    quota::Scope::User
                }
                "api_key" => {
                    if !self.keys.iter().any(|key| key.id == *id) {
                        report.skipped("quotas", "its owner does not exist");
                        report.warn(format!("{owner}: left out, there is no key {id}"));
                        continue;
                    }
                    when.keys = Some(vec![id.clone()]);
                    quota::Scope::Key
                }
                "org" => {
                    when.scope = Scope::Only(vec![id.clone()]);
                    // Team keys now belong to the organization but never spent its budget.
                    let teams = self.teams.iter().filter(|t| t.organization_id == *id);
                    let shared = teams
                        .into_iter()
                        .any(|t| self.keys.iter().any(|k| k.team_id.as_ref() == Some(&t.id)));
                    if shared {
                        when.keys = Some(organization_keys(id, None));
                        report.warn(format!(
                            "{owner}: covers the organization's present keys only, add new ones"
                        ));
                    }
                    quota::Scope::Organization
                }
                "team" => {
                    let Some(team) = self.teams.iter().find(|t| t.id == *id) else {
                        report.skipped("quotas", "its owner does not exist");
                        report.warn(format!("{owner}: left out, there is no team {id}"));
                        continue;
                    };
                    when.scope = Scope::Only(vec![team.organization_id.clone()]);
                    when.keys = Some(organization_keys("", Some(id)));
                    report.warn(format!(
                        "{owner}: covers the present keys of team {} only, add new ones",
                        team.name
                    ));
                    quota::Scope::Organization
                }
                _ => {
                    report.skipped("quotas", "unknown owner kind");
                    continue;
                }
            };
            let pattern = row.model_pattern.as_deref().unwrap_or_default().trim();
            if !matches_all(pattern) {
                let names: BTreeSet<_> = self
                    .document
                    .providers
                    .iter()
                    .flat_map(config::Provider::routed_models)
                    .filter(|(_, native)| glob(pattern, native))
                    .map(|(name, _)| name.clone())
                    .collect();
                let mut covered: Vec<_> = names.iter().cloned().map(ModelMember::Id).collect();
                let providers = &self.document.providers;
                let later = providers
                    .iter()
                    .map(|provider| format!("{}/{pattern}", provider.name))
                    .filter(|later| {
                        let mut present = providers.iter().flat_map(|p| p.models.keys());
                        !present.any(|name| glob(later, name) && !names.contains(name))
                    });
                covered.extend(later.map(ModelMember::Glob));
                let groups = &mut self.document.accounting.rules.groups.public_models;
                let id = member_group(groups, "models", pattern, covered);
                when.public_models.groups = Some(vec![id]);
            }
            let kind = Kind::Budget {
                measure: Measure::Money("USD".into()),
                maximum: row.limit_value,
                enforcement: Enforcement::Soft,
                window: Window::Calendar(period),
            };
            self.limit(quota_rule(&row.id), when, scope, kind);
            report.migrated("quotas");
        }
    }

    /// An operator limit, counted for every credential on its own.
    fn supply_limit(&mut self, row: &Quota, owner: &str, report: &mut Report) {
        let measure = match row.metric.trim().to_ascii_lowercase().as_str() {
            "cost" => Some((Measure::Money("USD".into()), row.limit_value)),
            "requests" => Some((Measure::Quantity(Metric::Requests), row.limit_value / ATOMS)),
            _ => None,
        };
        let (Some((measure, maximum @ 0..)), Some(period)) = (measure, calendar(row)) else {
            report.skipped("quotas", "invalid, ignored by v4");
            return;
        };
        let id = &row.owner_id;
        let mut when = Condition::default();
        if row.owner_kind == CREDENTIAL {
            when.credentials = Some(vec![id.clone()]);
        } else {
            when.providers = only([id.clone()]);
            // A credential's own limit of the same name replaced this one.
            let replaced = |credential: &Credential| {
                self.data.quotas.iter().any(|own| {
                    own.enabled
                        && own.owner_kind == CREDENTIAL
                        && own.owner_id == credential.id
                        && own.window_key == row.window_key
                })
            };
            let (own, covered): (Vec<_>, Vec<_>) = self
                .data
                .credentials
                .iter()
                .filter(|c| c.provider_id == *id)
                .partition(|c| replaced(c));
            if !own.is_empty() {
                when.credentials = Some(covered.iter().map(|c| c.id.clone()).collect());
                report.warn(format!(
                    "{owner}: covers the provider's present credentials without a limit of \
                     their own, add new ones"
                ));
            }
        }
        let pattern = row.model_pattern.as_deref().unwrap_or_default().trim();
        if !matches_all(pattern) {
            let provider = if row.owner_kind == PROVIDER {
                Some(id)
            } else {
                let credential = self.data.credentials.iter().find(|c| c.id == *id);
                credential.map(|c| &c.provider_id)
            };
            let Some(provider) = provider else {
                report.skipped("quotas", "its owner does not exist");
                return;
            };
            let member = UpstreamMember {
                provider: provider.clone(),
                model: ModelMember::Glob(pattern.to_owned()),
            };
            let groups = &mut self.document.accounting.rules.groups.upstream_models;
            let id = member_group(groups, "upstream", pattern, vec![member]);
            when.upstream_models.groups = Some(vec![id]);
        }
        report.warn(format!(
            "{owner}: limits a {}, what its present window has used is not carried over",
            row.owner_kind
        ));
        let id = quota_rule(&row.id);
        let accounting = &mut self.document.accounting;
        accounting
            .rules
            .limits
            .push(rule(id.clone(), when, Side::Upstream));
        let kind = Kind::Budget {
            measure,
            maximum,
            enforcement: Enforcement::Soft,
            window: Window::Calendar(period),
        };
        let scope = quota::Scope::Credential;
        accounting
            .constraints
            .insert(id, Constraint { scope, kind });
        report.migrated("quotas");
    }

    fn prices(&mut self, report: &mut Report) -> Result<()> {
        let data = self.data;
        let mut converted: Vec<Option<std::result::Result<Vec<Price>, &'static str>>> = Vec::new();
        for row in &data.price_rules {
            let known = row.currency.eq_ignore_ascii_case("USD");
            let rates: Vec<_> = data
                .price_rates
                .iter()
                .filter(|r| r.price_rule_id == row.id)
                .collect();
            let tiers: Vec<_> = data
                .price_tiers
                .iter()
                .filter(|t| t.price_rule_id == row.id)
                .collect();
            let reason = match (row.enabled, known) {
                (false, _) => Some("disabled in v4"),
                (_, false) => Some("not in USD, ignored by v4"),
                _ => None,
            };
            for (table, count) in [
                ("price_rules", 1),
                ("price_rates", rates.len()),
                ("price_tiers", tiers.len()),
            ] {
                for _ in 0..count {
                    match reason {
                        Some(reason) => report.skipped(table, reason),
                        None => report.migrated(table),
                    }
                }
            }
            converted.push(reason.is_none().then(|| prices::convert(&rates, &tiers)));
        }

        let mut rules = Vec::new();
        let books = &mut self.document.accounting.books;
        for (row, prices) in data.price_rules.iter().zip(&converted) {
            let Some(prices) = prices else { continue };
            let owner = format!("price rule {}", row.id);
            // One price for both modes is only right if both had it.
            let split = other_mode(row.operation.as_deref()).is_some_and(|other| {
                !data.price_rules.iter().zip(&converted).any(|(twin, same)| {
                    twin.operation.as_deref() == Some(other)
                        && twin.provider_id == row.provider_id
                        && twin.model_pattern == row.model_pattern
                        && same.as_ref() == Some(prices)
                })
            });
            let prices = match prices {
                _ if split => Err("a price for only one of streaming and buffered calls"),
                Ok(prices) => Ok(prices),
                Err(reason) => Err(*reason),
            };
            let prices = match prices {
                Ok(prices) => {
                    let mut unmeasured: Vec<_> = prices::unmeasured(prices).collect();
                    unmeasured.dedup();
                    if !unmeasured.is_empty() {
                        report.warn(format!(
                            "{owner}: v5 does not count {} and will not bill it",
                            unmeasured.join(", ")
                        ));
                    }
                    let new: Vec<_> = prices::new_charges(prices).collect();
                    if !new.is_empty() {
                        report.warn(format!(
                            "{owner}: v4 had a price for {} but never counted them. v5 does, \
                             and bills them",
                            new.join(", ")
                        ));
                    }
                    Some(prices)
                }
                Err(reason) => {
                    report.warn(format!(
                        "{owner} ({}): has {reason}. Its calls are free until it \
                         has a price",
                        row.model_pattern
                    ));
                    None
                }
            };
            let mut tariff = None;
            let operations = operations(row.operation.as_deref());
            for provider in &self.document.providers {
                if row
                    .provider_id
                    .as_ref()
                    .is_some_and(|id| *id != provider.id)
                {
                    continue;
                }
                let everything = matches_all(&row.model_pattern);
                let served: Vec<_> = provider
                    .routed_models()
                    .filter(|(_, native)| glob(&row.model_pattern, native))
                    .collect();
                if served.is_empty() && !everything {
                    continue;
                }
                let tariff = tariff.get_or_insert_with(|| match prices {
                    Some(prices) => Tariff::Book(book(books, &label(&row.model_pattern), prices)),
                    None => Tariff::Free,
                });
                let owner = data.providers.iter().find(|p| p.id == provider.id);
                let owner = owner.map_or(&provider.name, |p| &p.name);
                let id = format!("{owner}/{}", label(&row.model_pattern));
                let id = free(&id, |id| rules.iter().any(|r: &Rule<Tariff>| r.id == id));
                let mut when = Condition {
                    providers: only([provider.id.clone()]),
                    operations: operations.clone(),
                    ..Default::default()
                };
                if !everything {
                    let models: BTreeSet<_> = served.iter().map(|(_, native)| *native).collect();
                    let models = models.into_iter().map(|model| UpstreamModel {
                        provider: provider.id.clone(),
                        model: model.clone(),
                    });
                    when.upstream_models = Selector {
                        ids: Some(models.collect()),
                        ..Default::default()
                    };
                }
                rules.push(rule(id, when, tariff.clone()));
            }
            if tariff.is_none() {
                report.warn(format!(
                    "{owner}: {:?} matches no migrated model, its price is left out",
                    row.model_pattern
                ));
            }
        }
        self.document.accounting.rules.prices = rules;
        Ok(())
    }
}

/// Teams have no counterpart. The audience of their credentials is a group.
fn owner(credential: &Credential) -> Option<routing::Owner> {
    let user = credential.user_id.clone().map(routing::Owner::User);
    let organization = || match credential.team_id {
        Some(_) => None,
        None => credential.organization_id.clone(),
    };
    user.or_else(|| organization().map(routing::Owner::Organization))
}

fn team_group(index: usize) -> String {
    format!("v4_team_{}", index + 1)
}

pub fn quota_rule(id: &str) -> String {
    format!("v4-quota-{id}")
}

/// What v4 knew about each model, by provider. The operator could edit all of
/// it, so none of it may be replaced by what the vendor lists.
pub fn facts(data: &Data) -> Result<BTreeMap<&str, Vec<(String, Facts)>>> {
    let mut found: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for row in &data.provider_models {
        let mut facts: Facts = serde_json::from_str(&row.metadata)
            .map_err(|_| format!("model {}: malformed metadata", row.upstream_name))?;
        // Both are public names now.
        facts.retain(|key, value| {
            !value.is_null() && !matches!(key.as_str(), "variants" | "expose_base")
        });
        if !facts.is_empty() {
            let models = found.entry(&row.provider_id).or_default();
            models.push((row.upstream_name.clone(), facts));
        }
    }
    Ok(found)
}

/// None for the rows v4 skipped.
pub fn period(row: &Quota) -> Option<quota::Period> {
    if !row.metric.eq_ignore_ascii_case("cost") || row.limit_value < 0 {
        return None;
    }
    calendar(row)
}

fn calendar(row: &Quota) -> Option<quota::Period> {
    let seconds = match row.period.trim().to_ascii_lowercase().as_str() {
        "5h" => 5 * 3600,
        "1d" => 86400,
        "7d" => 7 * 86400,
        "1m" => return serde_json::from_value(json!({"month": "UTC"})).ok(),
        "total" => return Some(quota::Period::Total),
        _ => u64::try_from(row.period_seconds?).ok()?,
    };
    Some(quota::Period::Fixed {
        anchor_ms: row.anchor_at_ms.unwrap_or(0),
        duration_ms: NonZeroU64::new(seconds.checked_mul(1000)?)?,
    })
}

/// A provider connection for the encrypted store.
pub fn profile(provider: &Provider, credentials: &[Credential]) -> Result<Value> {
    let mut config: Value = serde_json::from_str(&provider.config)
        .map_err(|_| format!("provider {}: malformed config", provider.name))?;
    // v4 treats null settings as absent.
    remove_nulls(&mut config);
    let config = match config {
        Value::Object(config) => config,
        _ => Map::new(),
    };
    let ids: Vec<_> = credentials
        .iter()
        .filter(|credential| credential.provider_id == provider.id)
        .map(|credential| &credential.id)
        .collect();
    Ok(json!({
        "channel": provider.channel,
        "base_url": provider.base_url.as_deref().unwrap_or_default(),
        "credential_ids": ids,
        "channel_config": config,
    }))
}

fn remove_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, value| !value.is_null());
            map.values_mut().for_each(remove_nulls);
        }
        Value::Array(list) => {
            list.retain(|value| !value.is_null());
            list.iter_mut().for_each(remove_nulls);
        }
        _ => {}
    }
}

/// v4 had random IDs where v5 shows a name.
fn label(pattern: &str) -> String {
    match pattern.replace('*', "").trim_matches([' ', '-', '/', '.']) {
        "" => "all-models".into(),
        name => name.into(),
    }
}

fn free(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let numbered = (2..).map(|n| format!("{name}-{n}"));
    let mut names = std::iter::once(name.to_owned()).chain(numbered);
    names.find(|name| !taken(name)).unwrap_or_default()
}

/// The ID of a book with these prices. Equal ones share it.
fn book(books: &mut Vec<Named<Book>>, name: &str, prices: &[Price]) -> String {
    let terms = Book {
        currency: "USD".into(),
        subscription: false,
        cards: vec![Card {
            models: None,
            operations: None,
            prices: prices.to_vec(),
            adjustments: Vec::new(),
            context: vec![
                Metric::InputTokens,
                Metric::CacheReadTokens,
                Metric::CacheWriteTokens,
            ],
            mixed_cache: MixedCache::Total,
        }],
    };
    if let Some(same) = books.iter().find(|book| book.terms == terms) {
        return same.id.clone();
    }
    let id = free(name, |id| books.iter().any(|book| book.id == id));
    books.push(Named {
        id: id.clone(),
        terms,
    });
    id
}
