//! The configuration an operator publishes, and its compilation into the
//! immutable parts of an execution runtime.
mod check;

use crate::{
    engine::{
        accounting::{self, Accounting},
        execution,
        routing::{self, Router},
    },
    management::ManagementError,
    observability::{CaptureConfig, RedactedNames},
    rewrite::{self, Rules},
    scheduler::policy::{
        Capacity, CredentialStrategy, Fallback, Policy, Select, Selection, Strategy,
    },
    store::Retention,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU32,
    sync::Arc,
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ConfigDocument"))]
pub struct Document {
    pub network: super::NetworkSettings,
    pub clients: super::ClientSettings,
    pub providers: Vec<Provider>,
    pub mcp_servers: Vec<super::McpServer>,
    pub offers: BTreeMap<String, super::organization::Offers>,
    /// How long an idle session keeps preferring its last credential.
    pub session_ttl_secs: NonZeroU32,
    /// The revision in its rules is replaced by the published one.
    pub accounting: accounting::Config,
    pub default_strategy: Policy,
    pub strategies: HashMap<String, Policy>,
    pub rewrites: Vec<rewrite::Rule>,
    pub rule_sets: Vec<super::RuleSet>,
    /// Rule sets by provider ID, in execution order.
    pub provider_rule_sets: BTreeMap<String, Vec<super::RuleSetBinding>>,
    pub execution: Execution,
    pub capture: CaptureConfig,
    pub trace: bool,
    pub redaction: RedactedNames,
    pub retention: Retention,
    pub tokenizers: crate::TokenizerConfig,
    pub instance: super::InstanceSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub channel: String,
    pub pool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub network: Option<super::NetworkBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub timeouts: Option<super::ProviderTimeouts>,
    #[serde(default)]
    pub weight: Option<u64>,
    /// How a credential is picked. Follows the scheduling policy if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub credential_strategy: Option<CredentialStrategy>,
    /// Send the reasoning of earlier turns that a request carries. Enabled if
    /// omitted.
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    #[cfg_attr(feature = "ts", ts(as = "Option<bool>", optional))]
    pub forward_thinking: bool,
    #[serde(default)]
    pub credentials: Vec<routing::Credential>,
    /// Native model by public product. Other products never reach this provider.
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    /// Tiers, weights and further native models, by public product in `models`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts",
        ts(as = "Option<BTreeMap<String, routing::ModelRoute>>", optional)
    )]
    pub model_routes: BTreeMap<String, routing::ModelRoute>,
    /// Publish models that the vendor newly lists under their own names.
    /// Existing entries are never changed or removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts", ts(as = "Option<bool>", optional))]
    pub sync_models: bool,
    /// How client operations are served, by operation key. An empty map uses
    /// every default. Only a provider without the map takes over the routing
    /// of a connection from before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub operation_routes: Option<BTreeMap<String, super::OperationRoute>>,
    /// Connection and channel parameters registered by the host under this
    /// name. Secrets belong to the credential store, never to this document.
    #[serde(default)]
    pub profile: Option<String>,
}

pub(crate) fn enabled() -> bool {
    true
}

fn is_enabled(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct Execution {
    pub deadline_secs: NonZeroU32,
    pub resource_ttl_secs: NonZeroU32,
    /// Public gateway URL including the mount prefix. Omit for relative upload URLs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_base_url: Option<String>,
    pub stream_idle_secs: NonZeroU32,
    pub attempts: NonZeroU32,
    pub max_exchanges: NonZeroU32,
    /// Maximum bytes per framed record.
    pub event_limit: NonZeroU32,
    /// Maximum bytes of a request body, except for file uploads.
    pub document_limit: NonZeroU32,
    /// Maximum bytes of an uploaded file.
    pub upload_limit: NonZeroU32,
    /// Maximum bytes of an upstream response that has to be buffered.
    pub response_limit: NonZeroU32,
}

pub struct Compiled {
    pub router: Router,
    pub accounting: Arc<Accounting>,
    pub execution: execution::Config,
}

impl Default for Document {
    fn default() -> Self {
        let selection = || Selection {
            filter: None,
            order: Vec::new(),
            select: Select::WeightedRandom,
        };
        Self {
            network: Default::default(),
            clients: Default::default(),
            providers: Vec::new(),
            mcp_servers: Vec::new(),
            offers: Default::default(),
            session_ttl_secs: routing::Config::default().session_ttl_secs,
            accounting: Default::default(),
            default_strategy: Policy {
                rules: Vec::new(),
                default: Strategy {
                    pools: Vec::new(),
                    prefer_session: true,
                    providers: selection(),
                    credentials: selection(),
                    on_capacity: Capacity::Stop,
                    on_failure: Fallback::NextCandidate,
                },
            },
            strategies: HashMap::new(),
            rewrites: Vec::new(),
            rule_sets: Vec::new(),
            provider_rule_sets: Default::default(),
            execution: Default::default(),
            capture: Default::default(),
            trace: false,
            redaction: Default::default(),
            retention: Default::default(),
            tokenizers: Default::default(),
            instance: Default::default(),
        }
    }
}

impl Default for Execution {
    fn default() -> Self {
        let value = |n| NonZeroU32::new(n).unwrap();
        Self {
            deadline_secs: value(120),
            resource_ttl_secs: value(86400),
            upload_base_url: None,
            stream_idle_secs: value(120),
            attempts: value(3),
            max_exchanges: value(16),
            event_limit: value(32 << 20),
            document_limit: value(50 << 20),
            upload_limit: value(512 << 20),
            response_limit: value(256 << 20),
        }
    }
}

impl Document {
    /// Pass the router in use to keep the measured load of its credentials.
    pub fn compile(
        &self,
        revision: i64,
        previous: Option<&Router>,
    ) -> Result<Compiled, ManagementError> {
        check::references(self)?;
        self.check_mcp()?;
        self.instance.check()?;

        let config = routing::Config {
            providers: self
                .providers
                .iter()
                .filter(|provider| provider.enabled)
                .map(Provider::route)
                .collect(),
            session_ttl_secs: self.session_ttl_secs,
        };
        let router = match previous {
            Some(router) => router.reload(config),
            None => Router::new(config),
        }
        .map_err(|error| invalid("providers", error))?;

        let mut accounting = self.accounting.clone();
        accounting.rules.revision = revision as u64;
        accounting
            .rules
            .rewrites
            .extend(super::rule_sets::applications(self));
        let accounting = accounting.compile().map_err(|error| {
            let field = match error {
                accounting::Error::Limit(_) => "accounting.rules.limits",
                accounting::Error::Policy(_) => "accounting.rules",
                _ => "accounting",
            };
            invalid(field, error)
        })?;

        let rewrites = Rules::new(self.rewrites.clone())
            .map_err(|e| invalid("rewrites", format_args!("{}: {}", e.rule, e.reason)))?;
        let limits = &self.execution;
        let upload_base_url = limits
            .upload_base_url
            .as_deref()
            .map(|base| {
                // Clients send their credentials to the address returned by start.
                // This origin must come exclusively from trusted configuration.
                url::Url::parse(base)
                    .ok()
                    .filter(|url| {
                        matches!(url.scheme(), "http" | "https")
                            && url.has_host()
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.query().is_none()
                            && url.fragment().is_none()
                    })
                    .ok_or_else(|| {
                        invalid(
                            "execution.upload_base_url",
                            "expected a public HTTP(S) gateway base URL",
                        )
                    })
            })
            .transpose()?;
        let secs = |n: NonZeroU32| Duration::from_secs(n.get().into());
        Ok(Compiled {
            router,
            accounting: Arc::new(accounting),
            execution: execution::Config {
                default: self.default_strategy.clone(),
                strategies: self.strategies.clone(),
                rewrites,
                deadline: secs(limits.deadline_secs),
                resource_ttl: secs(limits.resource_ttl_secs),
                upload_base_url,
                attempts: limits.attempts,
                provider_limits: self
                    .providers
                    .iter()
                    .filter_map(|p| Some((p.id.clone(), p.timeouts.clone()?)))
                    .collect(),
                max_exchanges: limits.max_exchanges,
                event_limit: limits.event_limit.get() as usize,
                document_limit: limits.document_limit.get() as usize,
                upload_limit: limits.upload_limit.get() as usize,
                response_limit: limits.response_limit.get() as usize,
                stream_idle: secs(limits.stream_idle_secs),
            },
        })
    }
}

impl Provider {
    /// Every public model with each native model that can serve it.
    pub fn routed_models(&self) -> impl Iterator<Item = (&String, &String)> {
        self.models.iter().flat_map(|(product, first)| {
            let route = self.model_routes.get(product).into_iter();
            let others = route.flat_map(|route| &route.alternatives);
            std::iter::once(first)
                .chain(others.map(|other| &other.model))
                .map(move |native| (product, native))
        })
    }

    /// Every native model that requests can reach. May repeat.
    pub fn upstream_models(&self) -> impl Iterator<Item = &String> {
        self.routed_models().map(|(_, native)| native)
    }

    fn route(&self) -> routing::Provider {
        routing::Provider {
            id: self.id.clone(),
            channel: self.channel.clone(),
            pool: self.pool.clone(),
            weight: self.weight,
            credential_strategy: self.credential_strategy,
            forward_thinking: self.forward_thinking,
            credentials: self.credentials.clone(),
            models: self.models.clone(),
            model_routes: self.model_routes.clone(),
        }
    }
}

fn invalid(field: impl ToString, reason: impl ToString) -> ManagementError {
    ManagementError::InvalidField {
        field: field.to_string(),
        reason: reason.to_string(),
    }
}
