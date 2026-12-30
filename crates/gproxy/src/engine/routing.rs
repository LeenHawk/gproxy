//! Resolve a public product into concrete targets and project them for the scheduler.
//! A plan is built once per request and reused by every decision on it.
mod binding;
mod load;
mod responses;

pub use binding::{bind, bound, unbind};
pub(super) use binding::{key, resource_key, unavailable, verify};
pub use load::Flight;
pub(super) use responses::{Issued, references};

use super::{Path, Target, access::Access, accounting::Accounting};
use crate::{
    Error, Route,
    billing::policy as access_policy,
    cache::Cache,
    resource,
    scheduler::{
        self, Action, Candidate, CandidateId, CredentialStrategy, Failed, Fallback, Metrics,
        Policy, Provider as ProviderView, View,
    },
    store::supply::{self, End, Supply, TargetSupply},
};
use load::Live;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    num::NonZeroU32,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub providers: Vec<Provider>,
    /// How long an idle session keeps preferring its last credential.
    pub session_ttl_secs: NonZeroU32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            session_ttl_secs: NonZeroU32::new(3600).unwrap(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub id: String,
    pub channel: String,
    #[serde(default)]
    pub weight: Option<u64>,
    #[serde(default)]
    pub credential_strategy: Option<CredentialStrategy>,
    #[serde(default = "crate::config::enabled")]
    pub forward_thinking: bool,
    pub credentials: Vec<Credential>,
    /// Native model by public product. Other products never reach this provider.
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    /// Settings and further native models of some products.
    #[serde(default)]
    pub model_routes: BTreeMap<String, ModelRoute>,
}

/// How a provider takes part in serving one public model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelRoute {
    /// Tier of the model named in `models`. The lowest tier with an eligible
    /// candidate serves, over all providers of the public model.
    #[cfg_attr(feature = "ts", ts(as = "Option<u32>", optional))]
    pub tier: u32,
    /// Share within the tier. The provider's weight if omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub weight: Option<u64>,
    /// More native models of this provider for the same public model.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts", ts(as = "Option<Vec<ModelAlternative>>", optional))]
    pub alternatives: Vec<ModelAlternative>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelAlternative {
    pub model: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<u32>", optional))]
    pub tier: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub weight: Option<u64>,
}

#[derive(Clone, Copy)]
struct Member<'a> {
    model: Option<&'a String>,
    tier: u32,
    weight: Option<u64>,
}

impl Provider {
    /// The native models of one public model, the one in `models` first.
    pub fn natives<'a>(&'a self, product: &str) -> impl Iterator<Item = &'a String> + use<'a> {
        self.members(Some(product))
            .filter_map(|member| member.model)
    }

    /// Every native model that requests can reach. May repeat.
    pub fn upstream_models(&self) -> impl Iterator<Item = &String> {
        self.models.keys().flat_map(|product| self.natives(product))
    }

    /// Without a product the provider takes part once, with its own weight.
    fn members<'a>(&'a self, product: Option<&str>) -> impl Iterator<Item = Member<'a>> + use<'a> {
        let unnamed = product.is_none().then_some(Member {
            model: None,
            tier: 0,
            weight: self.weight,
        });
        let named = product.and_then(|name| self.models.get(name).map(|model| (name, model)));
        let route = named.and_then(|(name, _)| self.model_routes.get(name));
        let first = named.map(|(_, model)| Member {
            model: Some(model),
            tier: route.map_or(0, |r| r.tier),
            weight: route.and_then(|r| r.weight).or(self.weight),
        });
        let others = route.into_iter().flat_map(|r| &r.alternatives);
        let others = others.map(|other| Member {
            model: Some(&other.model),
            tier: other.tier,
            weight: other.weight.or(self.weight),
        });
        unnamed.into_iter().chain(first).chain(others)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CredentialRef"))]
pub struct Credential {
    pub id: String,
    /// What people call it. Requests and records use the ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub label: Option<String>,
    /// Only requests of the owner use it, before any shared credential.
    /// Shared by the gateway if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub owner: Option<Owner>,
    #[serde(default)]
    pub weight: Option<u64>,
    /// Requests this instance runs in parallel before the scheduler sees the
    /// credential as full. Use a concurrent constraint for a shared hard limit.
    #[serde(default)]
    pub slots: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub network: Option<crate::config::NetworkBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CredentialOwner"))]
pub enum Owner {
    User(String),
    Organization(String),
}

impl Owner {
    pub(crate) fn audience(&self) -> access_policy::Audience {
        match self {
            Self::User(id) => access_policy::Audience {
                users: access_policy::Selector {
                    ids: Some(vec![id.clone()]),
                    ..Default::default()
                },
                ..Default::default()
            },
            Self::Organization(id) => access_policy::Audience {
                scope: access_policy::Scope::Only(vec![id.clone()]),
                ..Default::default()
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("duplicate provider {0}")]
    Provider(String),
    #[error("credential {0} is listed more than once")]
    Credential(String),
}

struct Node {
    config: Provider,
    /// Parallel to the configured credentials.
    live: Vec<Arc<Live>>,
}

pub struct Router {
    nodes: Vec<Arc<Node>>,
    session_ttl: Duration,
}

impl Router {
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        Self::build(config, HashMap::new())
    }

    /// Apply a new configuration without losing the load of kept credentials.
    pub fn reload(&self, config: Config) -> Result<Self, ConfigError> {
        let live = self.nodes.iter().flat_map(|node| {
            let ids = node.config.credentials.iter().map(|c| c.id.clone());
            ids.zip(node.live.iter().cloned())
        });
        Self::build(config, live.collect())
    }

    fn build(config: Config, mut known: HashMap<String, Arc<Live>>) -> Result<Self, ConfigError> {
        let (mut providers, mut credentials) = (HashSet::new(), HashSet::new());
        for provider in &config.providers {
            if !providers.insert(&provider.id) {
                return Err(ConfigError::Provider(provider.id.clone()));
            }
            for credential in &provider.credentials {
                if !credentials.insert(&credential.id) {
                    return Err(ConfigError::Credential(credential.id.clone()));
                }
            }
        }
        let nodes = config.providers.into_iter().map(|config| {
            let live = config.credentials.iter();
            let live = live
                .map(|c| known.remove(&c.id).unwrap_or_default())
                .collect();
            Arc::new(Node { config, live })
        });
        Ok(Self {
            nodes: nodes.collect(),
            session_ttl: Duration::from_secs(config.session_ttl_secs.get().into()),
        })
    }

    /// The configured providers, independent of availability and scheduling.
    pub(super) fn providers(&self) -> impl Iterator<Item = &Provider> {
        self.nodes.iter().map(|node| &node.config)
    }

    /// Project a native catalog through product aliases and the same
    /// candidate permissions used by execution.
    pub(super) fn filter_models(
        &self,
        caller: &access_policy::Caller<'_>,
        target: &Target,
        reply: &mut crate::transport::Response,
    ) -> Result<(), Error> {
        use crate::transport::Body;
        let provider = &self
            .nodes
            .iter()
            .find(|n| n.config.id == target.provider)
            .ok_or(Error::NoTarget)?
            .config;
        let Body::Complete(bytes) = &mut reply.body else {
            return Err(Error::Unavailable);
        };
        let mut value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| Error::NoTarget)?;
        let gemini = target.operation.dialect() == crate::protocol::Dialect::Gemini;
        if gemini && value.is_object() && value["models"].is_null() {
            value["models"] = serde_json::Value::Array(Vec::new());
        }
        let key = if value.get("models").is_some() {
            "models"
        } else {
            "data"
        };
        let list = value
            .get_mut(key)
            .and_then(|v| v.as_array_mut())
            .ok_or(Error::NoTarget)?;
        let mut visible = Vec::new();
        for product in provider.models.keys() {
            let mut natives = provider.natives(product).filter(|model| {
                let candidate = access_policy::Candidate {
                    provider: &provider.id,
                    channel: &provider.channel,
                    upstream_model: Some(model),
                };
                let candidates = [(candidate, target.credential_id.as_str())];
                caller.can_call("list_models", product, &candidates)
            });
            // Described by the first of its models that the upstream knows.
            if let Some(native) = natives.find_map(|model| {
                list.iter().find(|v| {
                    let id = if gemini {
                        &v["name"]
                    } else {
                        v.get("id").unwrap_or(&v["slug"])
                    };
                    id.as_str()
                        .is_some_and(|s| s == model || s.strip_prefix("models/") == Some(model))
                })
            }) {
                let mut public = native.clone();
                let field = if gemini {
                    "name"
                } else if public.get("id").is_some() {
                    "id"
                } else {
                    "slug"
                };
                public[field] = if gemini {
                    format!("models/{product}").into()
                } else {
                    product.clone().into()
                };
                visible.push(public);
            }
        }
        // Cursors remain valid only if the catalog kept every ID in order.
        if *list == visible {
            return Ok(());
        }
        *list = visible;
        if let Some(map) = value.as_object_mut() {
            if let Some(more) = map.get_mut("has_more") {
                *more = false.into();
            }
            for key in ["first_id", "last_id", "nextPageToken", "next_page_token"] {
                map.remove(key);
            }
        }
        *bytes = value.to_string().into();
        reply.headers.remove(http::header::CONTENT_LENGTH);
        Ok(())
    }

    /// Return None from `path` if the channel cannot serve the target, even
    /// with a conversion.
    pub async fn plan<'a>(
        &'a self,
        route: &Route,
        access: &'a Access<'a>,
        cache: &dyn Cache,
        path: impl Fn(&Target) -> Option<Path> + Send,
    ) -> Result<Plan<'a>, Error> {
        let owner = if route.session.is_some() || !route.resources.is_empty() {
            access.identity().namespace()
        } else {
            String::new()
        };
        let model = route.model.as_deref();
        let session = route
            .session
            .as_deref()
            .map(|id| binding::session_key(&owner, model, id));
        let keys: Vec<_> = route
            .resources
            .iter()
            .filter_map(|resource| binding::resource_key(&owner, resource))
            .chain(session.clone())
            .collect();
        let mut found = if keys.is_empty() {
            Vec::new()
        } else {
            cache.get_many(&keys).await.map_err(binding::unavailable)?
        };
        let preferred = session.as_ref().and_then(|_| found.pop()).flatten();

        // An unknown resource and one of another caller are indistinguishable.
        let mut required: Option<Vec<u8>> = None;
        for entry in found {
            let holder = entry
                .ok_or(Error::Resource(resource::Error::NotFound))?
                .value;
            if required.as_ref().is_some_and(|other| *other != holder) {
                return Err(Error::NoTarget);
            }
            required = Some(holder);
        }

        let mut denied = false;
        let mut authorized = false;
        let mut options = Vec::new();
        let mut groups = Vec::new();
        let members = self
            .nodes
            .iter()
            .flat_map(|node| node.config.members(model).map(move |member| (node, member)));
        for (node, member) in members {
            let Provider {
                id,
                channel,
                credentials,
                ..
            } = &node.config;
            let native = member.model;
            let Ok(allowed) = access.target(access_policy::Candidate {
                provider: id,
                channel,
                upstream_model: native.map(String::as_str),
            }) else {
                denied |= required
                    .as_ref()
                    .is_none_or(|holder| credentials.iter().any(|c| c.id.as_bytes() == holder));
                continue;
            };
            let start = options.len();
            for (slot, credential) in credentials.iter().enumerate() {
                if required
                    .as_ref()
                    .is_some_and(|holder| holder != credential.id.as_bytes())
                {
                    continue;
                }
                if access.facts(&allowed, &credential.id).is_err() {
                    denied = true;
                    continue;
                }
                authorized = true;
                let mut target = Target {
                    provider: id.clone(),
                    credential_id: credential.id.clone(),
                    model: native.cloned(),
                    operation: route.operation,
                };
                let Some(path) = path(&target) else {
                    continue;
                };
                if let Path::Convert(converter) = path {
                    target.operation = converter.target();
                }
                options.push(Entry {
                    choice: Choice {
                        target,
                        channel: channel.clone(),
                        path,
                        forward_thinking: node.config.forward_thinking,
                    },
                    slot,
                    rank: match credential.owner {
                        Some(Owner::User(_)) => 0,
                        Some(Owner::Organization(_)) => 1,
                        None => 2,
                    },
                    preferred: preferred.as_ref().is_some_and(|entry| {
                        binding::prefers(&entry.value, &credential.id, native.map(String::as_str))
                    }),
                });
            }
            if options.len() > start {
                groups.push(Group {
                    provider_groups: allowed.provider_groups().to_vec(),
                    model_groups: allowed.model_groups().to_vec(),
                    node: node.clone(),
                    tier: member.tier,
                    weight: member.weight,
                    options: start..options.len(),
                });
            }
        }
        if options.is_empty() {
            return Err(if denied && !authorized {
                Error::Forbidden
            } else {
                Error::NoTarget
            });
        }
        Ok(Plan {
            options,
            groups,
            session: session.map(|key| (key, self.session_ttl)),
        })
    }
}

#[derive(Clone)]
pub struct Choice {
    /// Names the native operation, which a conversion changes.
    pub target: Target,
    pub channel: String,
    pub path: Path,
    /// Whether the provider receives the reasoning of earlier turns.
    pub forward_thinking: bool,
}

struct Entry {
    choice: Choice,
    slot: usize,
    /// Lower ones serve first.
    rank: u8,
    preferred: bool,
}

/// The options of one provider for one native model.
struct Group<'a> {
    provider_groups: Vec<&'a str>,
    model_groups: Vec<&'a str>,
    node: Arc<Node>,
    tier: u32,
    weight: Option<u64>,
    options: Range<usize>,
}

pub struct Plan<'a> {
    options: Vec<Entry>,
    groups: Vec<Group<'a>>,
    session: Option<(String, Duration)>,
}

/// Facts of one decision. Reload the supply for every new one.
pub struct Selection<'a> {
    pub supply: &'a Supply,
    pub accounting: &'a Accounting,
    pub scheduler: &'a scheduler::Runtime,
    pub policy: &'a Policy<'a>,
    pub request: scheduler::Request<'a>,
    pub failed: Option<Failed<'a>>,
    pub deadline: Instant,
    pub excluded: &'a HashSet<u64>,
    pub now_ms: i64,
}

impl Plan<'_> {
    pub(super) fn multiple(&self) -> bool {
        self.options.len() > 1
    }
    pub(super) fn exclude_provider(&self, provider: &str, excluded: &mut HashSet<u64>) {
        for group in self.groups.iter().filter(|g| g.node.config.id == provider) {
            excluded.extend(group.options.clone().map(|index| index as u64));
        }
    }

    pub(super) fn can_switch(
        &self,
        id: CandidateId,
        fallback: Fallback,
        excluded: &HashSet<u64>,
    ) -> bool {
        let Some(choice) = self.get(id) else {
            return false;
        };
        if matches!(fallback, Fallback::SameCredential) {
            return true;
        }
        self.options.iter().enumerate().any(|(index, item)| {
            let index = index as u64;
            let same = item.choice.target.provider == choice.target.provider;
            let model = item.choice.target.model == choice.target.model;
            !excluded.contains(&index)
                && match fallback {
                    Fallback::Stop | Fallback::SameCredential => false,
                    Fallback::NextCredential => same && model && index != id.0,
                    Fallback::NextProvider => !same,
                    Fallback::NextCandidate => index != id.0,
                }
        })
    }

    /// The credentials to load the supply of.
    pub fn credentials(&self) -> Vec<&str> {
        let mut ids: Vec<_> = self
            .options
            .iter()
            .map(|option| option.choice.target.credential_id.as_str())
            .collect();
        // Several native models share their credentials.
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn get(&self, id: CandidateId) -> Option<&Choice> {
        Some(&self.options.get(id.0 as usize)?.choice)
    }

    /// Count a dispatch as active until the returned value is dropped.
    pub fn begin(&self, id: CandidateId) -> Option<Flight> {
        let index = id.0 as usize;
        let option = self.options.get(index)?;
        let group = self.groups.iter().find(|g| g.options.contains(&index))?;
        Some(Flight::new(
            group.node.live[option.slot].clone(),
            option.choice.target.model.clone(),
            group.node.config.credentials[option.slot].slots,
        ))
    }

    /// Prefer this credential and native model for the session's next request.
    pub async fn remember(&self, id: CandidateId, cache: &dyn Cache) -> Result<(), Error> {
        if let (Some((key, ttl)), Some(choice)) = (&self.session, self.get(id)) {
            let target = &choice.target;
            let holder = binding::preference(&target.credential_id, target.model.as_deref());
            cache
                .put(key, holder, *ttl)
                .await
                .map_err(binding::unavailable)?;
        }
        Ok(())
    }

    /// Forbidden if the caller may use none of the targets, Unavailable if
    /// provider limits block the remaining ones, NoTarget if all were excluded.
    pub fn select(&self, selection: Selection<'_>) -> Result<Action, Error> {
        let Selection {
            supply,
            accounting,
            scheduler,
            policy,
            request,
            failed,
            deadline,
            excluded,
            now_ms,
        } = selection;
        let mut blocked = false;
        let mut found = false;
        let mut busy = None;
        let ranks: BTreeSet<u8> = self.options.iter().map(|option| option.rank).collect();
        for rank in ranks {
            let mut eligible = Vec::with_capacity(self.groups.len());
            for group in &self.groups {
                let mut candidates = Vec::with_capacity(group.options.len());
                for index in group.options.clone() {
                    let option = &self.options[index];
                    let credential = option.choice.target.credential_id.as_str();
                    let id = index as u64;
                    if option.rank != rank || excluded.contains(&id) {
                        continue;
                    }
                    let state = supply
                        .target(supply::Target {
                            credential_id: credential,
                            model: option.choice.target.model.as_deref(),
                            operation: option.choice.target.operation.kind().as_str(),
                        })
                        .filter(|state| {
                            let limits = accounting.credential_policy(credential);
                            state.block(limits, now_ms).is_none()
                        });
                    let Some(state) = state else {
                        blocked = true;
                        continue;
                    };
                    candidates.push(Candidate {
                        id: CandidateId(id),
                        credential_id: credential,
                        upstream_groups: &group.model_groups,
                        session_affinity: option.preferred,
                        metrics: group.node.metrics(option, &state, now_ms),
                    });
                }
                if !candidates.is_empty() {
                    eligible.push((group, candidates));
                }
            }
            if eligible.is_empty() {
                continue;
            }
            found = true;
            let providers: Vec<_> = eligible
                .iter()
                .map(|(group, candidates)| ProviderView {
                    id: &group.node.config.id,
                    model: self.options[group.options.start]
                        .choice
                        .target
                        .model
                        .as_deref(),
                    tier: group.tier,
                    groups: &group.provider_groups,
                    metrics: pooled(group.weight, candidates),
                    credential_strategy: group.node.config.credential_strategy,
                    candidates,
                })
                .collect();
            let action = scheduler.decide(
                policy,
                &View {
                    request,
                    session: self.session.as_ref().map(|(key, _)| key.as_str()),
                    providers: &providers,
                    failed,
                    deadline,
                },
            );
            match action {
                Action::Select(_) => return Ok(action),
                // Wait only if no later credential is free either.
                Action::WaitUntil(_) => busy = busy.or(Some(action)),
                Action::Stop => {}
            }
        }
        match busy {
            Some(action) => Ok(action),
            None if found => Ok(Action::Stop),
            None if blocked => Err(Error::Unavailable),
            None => Err(Error::NoTarget),
        }
    }
}

impl Node {
    /// Quota is the unused share of the tightest allowance, in millionths.
    /// Its reset is relative to now, like every other duration.
    fn metrics(&self, option: &Entry, state: &TargetSupply<'_>, now_ms: i64) -> Metrics {
        let config = &self.config.credentials[option.slot];
        let live = &self.live[option.slot];
        let active = live.active();
        let allowance = state.tightest(now_ms);
        Metrics {
            weight: config.weight,
            active_requests: Some(active),
            available_slots: config
                .slots
                .map(|slots| u64::from(slots).saturating_sub(active)),
            first_token_millis: live.first_token_millis(&option.choice.target.model),
            remaining_quota: allowance
                .and_then(|reading| reading.used_share())
                .map(|used| (supply::FULL - used).into()),
            quota_reset_millis: allowance.and_then(|reading| reading.end).map(|end| {
                let (End::Resets(at) | End::Expires(at)) = end;
                at.saturating_sub(now_ms).max(0) as u64
            }),
        }
    }
}

/// Load and slots add up. Other measurements are those of the best candidate.
fn pooled(weight: Option<u64>, candidates: &[Candidate<'_>]) -> Metrics {
    let known =
        |read: fn(&Metrics) -> Option<u64>| candidates.iter().filter_map(move |c| read(&c.metrics));
    Metrics {
        weight,
        active_requests: Some(known(|m| m.active_requests).sum()),
        available_slots: candidates.iter().map(|c| c.metrics.available_slots).sum(),
        first_token_millis: known(|m| m.first_token_millis).min(),
        remaining_quota: known(|m| m.remaining_quota).max(),
        quota_reset_millis: known(|m| m.quota_reset_millis).min(),
    }
}
