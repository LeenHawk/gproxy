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
        Candidate, CandidateId, Decision, DecisionView, Metrics, Provider as ProviderView,
        Scheduler, Trigger, policy::Policy,
    },
    store::supply::{self, End, Supply, TargetSupply},
};
use load::Live;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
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
    pub pool: String,
    #[serde(default)]
    pub weight: Option<u64>,
    pub credentials: Vec<Credential>,
    /// Native model by public product. Other products never reach this provider.
    #[serde(default)]
    pub models: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CredentialRef"))]
pub struct Credential {
    pub id: String,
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
        for (product, model) in &provider.models {
            let candidate = access_policy::Candidate {
                provider: &provider.id,
                channel: &provider.channel,
                upstream_model: Some(model),
            };
            if !caller.can_call(
                "list_models",
                product,
                &[(candidate, &target.credential_id)],
            ) {
                continue;
            }
            if let Some(native) = list.iter().find(|v| {
                let id = if gemini {
                    &v["name"]
                } else {
                    v.get("id").unwrap_or(&v["slug"])
                };
                id.as_str()
                    .is_some_and(|s| s == model || s.strip_prefix("models/") == Some(model))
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
        for node in &self.nodes {
            let Provider {
                id,
                channel,
                credentials,
                models,
                ..
            } = &node.config;
            let native = match model.map(|product| models.get(product)) {
                Some(None) => continue,
                native => native.flatten(),
            };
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
                let holds = |entry: &Vec<u8>| entry == credential.id.as_bytes();
                if !required.as_ref().is_none_or(holds) {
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
                    },
                    slot,
                    preferred: preferred.as_ref().is_some_and(|entry| holds(&entry.value)),
                });
            }
            if options.len() > start {
                groups.push(Group {
                    provider_groups: allowed.provider_groups().to_vec(),
                    model_groups: allowed.model_groups().to_vec(),
                    node: node.clone(),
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
            access,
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
}

struct Entry {
    choice: Choice,
    slot: usize,
    preferred: bool,
}

/// The options of one provider share its native model.
struct Group<'a> {
    provider_groups: Vec<&'a str>,
    model_groups: Vec<&'a str>,
    node: Arc<Node>,
    options: Range<usize>,
}

pub struct Plan<'a> {
    access: &'a Access<'a>,
    options: Vec<Entry>,
    groups: Vec<Group<'a>>,
    session: Option<(String, Duration)>,
}

/// Facts of one decision. Reload the supply for every new one.
pub struct Selection<'a> {
    pub streaming: bool,
    pub supply: &'a Supply,
    pub accounting: &'a Accounting,
    pub scheduler: &'a dyn Scheduler,
    pub policy: &'a Policy,
    pub trigger: Trigger<'a>,
    pub attempts_left: u32,
    pub deadline: Instant,
    pub excluded: &'a HashSet<u64>,
    pub now_ms: i64,
}

impl Plan<'_> {
    pub(super) fn multiple(&self) -> bool {
        self.options.len() > 1
    }
    pub(super) fn exclude_provider(&self, provider: &str, excluded: &mut HashSet<u64>) {
        if let Some(group) = self.groups.iter().find(|g| g.node.config.id == provider) {
            excluded.extend(group.options.clone().map(|index| index as u64));
        }
    }

    pub(super) fn can_switch(
        &self,
        id: CandidateId,
        fallback: &crate::scheduler::policy::Fallback,
        excluded: &HashSet<u64>,
    ) -> bool {
        use crate::scheduler::policy::Fallback;
        let Some(choice) = self.get(id) else {
            return false;
        };
        match fallback {
            Fallback::Stop => false,
            Fallback::SameCredential => true,
            Fallback::NextProvider | Fallback::NextCredential => {
                self.options.iter().enumerate().any(|(index, item)| {
                    let same = item.choice.target.provider == choice.target.provider;
                    let available = !excluded.contains(&(index as u64));
                    available
                        && if matches!(fallback, Fallback::NextProvider) {
                            !same
                        } else {
                            same && index != id.0 as usize
                        }
                })
            }
        }
    }

    /// The credentials to load the supply of.
    pub fn credentials(&self) -> Vec<&str> {
        self.options
            .iter()
            .map(|option| option.choice.target.credential_id.as_str())
            .collect()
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

    /// Prefer this credential for the session's next request.
    pub async fn remember(&self, id: CandidateId, cache: &dyn Cache) -> Result<(), Error> {
        if let (Some((key, ttl)), Some(choice)) = (&self.session, self.get(id)) {
            let holder = choice.target.credential_id.clone().into_bytes();
            cache
                .put(key, holder, *ttl)
                .await
                .map_err(binding::unavailable)?;
        }
        Ok(())
    }

    /// Forbidden if the caller may use none of the targets, Unavailable if
    /// provider limits block the remaining ones, NoTarget if all were excluded.
    pub fn select(&self, selection: Selection<'_>) -> Result<Decision, Error> {
        let Selection {
            streaming,
            supply,
            accounting,
            scheduler,
            policy,
            trigger,
            attempts_left,
            deadline,
            excluded,
            now_ms,
        } = selection;
        let mut blocked = false;
        let mut eligible = Vec::with_capacity(self.groups.len());
        for group in &self.groups {
            let mut candidates = Vec::with_capacity(group.options.len());
            for index in group.options.clone() {
                let option = &self.options[index];
                let credential = option.choice.target.credential_id.as_str();
                let id = index as u64;
                if excluded.contains(&id) {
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
                eligible.push((&group.node.config, group, candidates));
            }
        }
        if eligible.is_empty() {
            return Err(if blocked {
                Error::Unavailable
            } else {
                Error::NoTarget
            });
        }
        let providers: Vec<_> = eligible
            .iter()
            .map(|(config, target, candidates)| ProviderView {
                id: &config.id,
                pool: &config.pool,
                groups: &target.provider_groups,
                metrics: pooled(config.weight, candidates),
                candidates,
            })
            .collect();
        scheduler
            .decide(
                policy,
                &DecisionView {
                    request: self.access.scheduling(streaming),
                    providers: &providers,
                    trigger,
                    attempts_left,
                    deadline,
                },
            )
            .map_err(Error::Policy)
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
            healthy: true,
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
        healthy: true,
        weight,
        active_requests: Some(known(|m| m.active_requests).sum()),
        available_slots: candidates.iter().map(|c| c.metrics.available_slots).sum(),
        first_token_millis: known(|m| m.first_token_millis).min(),
        remaining_quota: known(|m| m.remaining_quota).max(),
        quota_reset_millis: known(|m| m.quota_reset_millis).min(),
    }
}
