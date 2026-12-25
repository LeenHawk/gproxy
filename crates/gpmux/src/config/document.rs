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
    observability::CaptureConfig,
    rewrite::{self, Rules},
    scheduler::policy::{Capacity, Fallback, Policy, Select, Selection, Strategy},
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
    pub providers: Vec<Provider>,
    pub offers: BTreeMap<String, super::organization::Offers>,
    /// How long an idle session keeps preferring its last credential.
    pub session_ttl_secs: NonZeroU32,
    /// The revision in its rules is replaced by the published one.
    pub accounting: accounting::Config,
    pub default_strategy: Policy,
    pub strategies: HashMap<String, Policy>,
    pub rewrites: Vec<rewrite::Rule>,
    pub execution: Execution,
    pub capture: CaptureConfig,
    pub trace: bool,
    pub retention: Retention,
    pub tokenizers: crate::TokenizerConfig,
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
    #[serde(default)]
    pub credentials: Vec<routing::Credential>,
    /// Native model by public product. Other products never reach this provider.
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    /// Connection and channel parameters registered by the host under this
    /// name. Secrets belong to the credential store, never to this document.
    #[serde(default)]
    pub profile: Option<String>,
}

fn enabled() -> bool {
    true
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
    /// Maximum bytes of a JSON body that has to be buffered.
    pub document_limit: NonZeroU32,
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
            providers: Vec::new(),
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
                    on_failure: Fallback::NextCredential,
                },
            },
            strategies: HashMap::new(),
            rewrites: Vec::new(),
            execution: Default::default(),
            capture: Default::default(),
            trace: false,
            retention: Default::default(),
            tokenizers: Default::default(),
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
            event_limit: value(4 << 20),
            document_limit: value(32 << 20),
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
                stream_idle: secs(limits.stream_idle_secs),
            },
        })
    }
}

impl Provider {
    fn route(&self) -> routing::Provider {
        routing::Provider {
            id: self.id.clone(),
            channel: self.channel.clone(),
            pool: self.pool.clone(),
            weight: self.weight,
            credentials: self.credentials.clone(),
            models: self.models.clone(),
        }
    }
}

fn invalid(field: impl ToString, reason: impl ToString) -> ManagementError {
    ManagementError::InvalidField {
        field: field.to_string(),
        reason: reason.to_string(),
    }
}
