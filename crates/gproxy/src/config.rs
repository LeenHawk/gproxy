//! A native host publishes configuration as one immutable execution snapshot.
pub mod clients;
mod document;
mod exit;
mod host;
mod impact;
mod instance;
mod mcp;
mod network;
mod routes;
mod rule_sets;
pub use exit::{ExitFailure, ProbeProxy, ProxyExit, ProxyExits};
pub use network::*;
pub use routes::{OperationRoute, OperationRouteRow};
pub use rule_sets::{RewriteGroup, RuleSet, RuleSetBinding};
pub mod organization;
pub use clients::{ClientSettings, OAuthClients};
pub use document::*;
pub use host::{EndpointFactory, Host, Logs, Registry};
pub use instance::{Font, InstanceSettings, is_public_url};
pub(crate) use mcp::server_url;
pub use mcp::{McpCredential, McpServer};

use crate::{
    Call, Connect, Connection, Error, Gateway, Reply, TokenizerManager,
    config_sync::ConfigSync,
    engine::{
        Maintenance,
        accounting::Accounting,
        execution::{Entrance, Mount, Runtime},
    },
    management::{ManagementError, accounts::SignIn},
    store::{self, ConfigSnapshot, Store},
};
use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Mutex, task::JoinHandle};

type Result<T> = std::result::Result<T, ManagementError>;

/// Keep the snapshot while using any of its services. An in-flight exchange
/// and its settlement always use the same policy and prices.
pub struct Snapshot {
    pub revision: i64,
    pub document: Document,
    pub(crate) network: Arc<Network>,
    pub runtime: Arc<Runtime>,
    pub accounting: Arc<Accounting>,
    pub tokenizers: TokenizerManager,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ConfigStatus"))]
pub struct Status {
    pub active_revision: i64,
    pub stored_revision: i64,
    pub rejected_revision: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ConfigPreview"))]
pub struct Preview {
    pub base_revision: i64,
    pub changed_sections: Vec<String>,
    pub affected_organizations: Vec<String>,
    pub global: bool,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub enabled_providers: usize,
    pub credentials: usize,
}

pub(crate) fn conflict() -> ManagementError {
    ManagementError::Conflict {
        reason: "configuration changed, reload before editing".into(),
    }
}

/// Holds the shared resources, immutable active state and one writer per
/// instance. No publication lock is taken while serving a gateway request.
struct Instance {
    host: Host,
    sync: ConfigSync,
    active: ArcSwap<Snapshot>,
    writer: Mutex<Option<Maintenance>>,
    rejected: AtomicI64,
    _temporary: Option<tempfile::TempDir>,
}

struct Watcher(JoinHandle<()>);

impl Drop for Watcher {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone)]
pub struct Manager {
    instance: Arc<Instance>,
    _watcher: Arc<Watcher>,
}

impl Manager {
    /// The initial document is used only for a new database. It should
    /// explicitly authorize at least one interactive platform administrator.
    pub async fn open(mut host: Host, initial: Document) -> Result<Self> {
        let mut temporary = None;
        if host.file_storage.is_none() {
            let (dir, files) = host::temporary().map_err(|error| {
                tracing::error!(%error, "cannot create a directory for temporary files");
                ManagementError::Unavailable
            })?;
            temporary = Some(dir);
            host.file_storage = Some(files);
        }
        let sync = ConfigSync::new(host.store.clone(), host.cache.clone());
        let snapshot = loop {
            if let Some(current) = host.store.load_config::<Document>().await? {
                break host
                    .build(current.value, current.revision, None, false)
                    .await?;
            }
            let candidate = host.build(initial.clone(), 1, None, true).await?;
            match host.store.save_config(0, &candidate.document).await {
                Ok(_) => break candidate,
                Err(store::Error::Conflict) => continue,
                Err(e) => return Err(e.into()),
            }
        };
        host.discard(None, &snapshot.document).await;
        let maintenance = host.maintenance(&snapshot.document);
        let interval = Duration::from_secs(host.poll_interval_secs.get());
        let mut changes = sync.watch(interval);
        let instance = Arc::new(Instance {
            host,
            sync,
            active: ArcSwap::from_pointee(snapshot),
            writer: Mutex::new(maintenance),
            rejected: AtomicI64::new(0),
            _temporary: temporary,
        });
        let weak = Arc::downgrade(&instance);
        let watcher = tokio::spawn(async move {
            loop {
                let Some(current) = weak.upgrade() else {
                    break;
                };
                let revision = current.active.load().revision;
                drop(current);
                let result = match changes.next::<Document>(revision).await {
                    Ok(next) => {
                        let Some(host) = weak.upgrade() else {
                            break;
                        };
                        host.apply(next).await
                    }
                    Err(_) => Err(ManagementError::Unavailable),
                };
                if result.is_err() {
                    tracing::warn!(
                        revision,
                        "configuration refresh failed, retaining current snapshot"
                    );
                    tokio::time::sleep(interval).await;
                }
            }
        });
        Ok(Self {
            instance,
            _watcher: Arc::new(Watcher(watcher)),
        })
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.instance.active.load_full()
    }

    pub(crate) fn cache(&self) -> &dyn crate::cache::Cache {
        &*self.instance.host.cache
    }

    pub(crate) fn seal(&self) -> Option<&dyn crate::Seal> {
        self.instance.host.seal.as_deref()
    }

    pub fn store(&self) -> &Store {
        &self.instance.host.store
    }

    pub async fn status(&self) -> Result<Status> {
        let stored_revision = self.store().config_revision().await?;
        let active_revision = self.instance.active.load().revision;
        let rejected = self.instance.rejected.load(Ordering::Acquire);
        Ok(Status {
            active_revision,
            stored_revision,
            rejected_revision: (rejected > active_revision).then_some(rejected),
        })
    }

    /// A manual refresh uses exactly the same path as a remote notification.
    pub async fn refresh(&self) -> Result<i64> {
        let applied = self.instance.active.load().revision;
        if let Some(next) = self.store().config_after::<Document>(applied).await? {
            self.instance.apply(next).await?;
        }
        Ok(self.instance.active.load().revision)
    }

    /// Authenticate an interactive user in the host before calling this.
    pub fn sign_in(&self, user_id: String) -> SignIn {
        SignIn::managed(self.clone(), user_id)
    }

    /// None unless the policy of the key names management actions.
    pub async fn key_sign_in(&self, secret: &str, now_ms: i64) -> Result<Option<SignIn>> {
        let caller = self.store().authenticate_key(secret, now_ms).await?;
        let snapshot = self.snapshot();
        let manages = |id: &str| {
            let policy = &snapshot.accounting.policy;
            policy
                .ceiling(id)
                .is_ok_and(|item| !item.management.is_empty())
        };
        Ok(caller
            .filter(|caller| caller.policy_id.as_deref().is_some_and(manages))
            .map(|caller| SignIn::key(self.clone(), caller)))
    }

    pub async fn admit(&self, entrance: &Entrance) -> std::result::Result<(), Error> {
        entrance.verify(self.store()).await.map(drop)
    }

    pub fn session(&self, entrance: Entrance) -> Session {
        Session {
            manager: self.clone(),
            entrance: Arc::new(entrance),
            client_ip: None,
            mount: None,
        }
    }

    /// Validate and assemble a candidate with no publication, cleanup or traffic.
    pub async fn preview(&self, expected: i64, document: Document) -> Result<Preview> {
        let current = self.snapshot();
        if current.revision != expected {
            return Err(conflict());
        }
        let revision = expected.checked_add(1).ok_or_else(conflict)?;
        let next = self
            .instance
            .host
            .build(document, revision, Some(&current), true)
            .await?;
        Ok(Preview::between(&current, &next.document))
    }

    /// Trusted host API. Interactive callers go through management permissions.
    pub async fn publish(&self, expected: i64, document: Document) -> Result<i64> {
        let state = &self.instance;
        let mut guard = state.writer.lock().await;
        let current = self.snapshot();
        if expected < current.revision {
            return Err(conflict());
        }
        let revision = expected.checked_add(1).ok_or_else(conflict)?;
        let next = state
            .host
            .build(document, revision, Some(&current), true)
            .await?;
        self.store().save_config(expected, &next.document).await?;
        // No await between commit confirmation and the local swap.
        state.activate(next, &mut guard).await;
        drop(guard);
        state.sync.notify(revision).await;
        Ok(revision)
    }
}

impl Instance {
    async fn apply(&self, next: ConfigSnapshot<Document>) -> Result<()> {
        let mut guard = self.writer.lock().await;
        let current = self.active.load_full();
        if next.revision <= current.revision {
            return Ok(());
        }
        let revision = next.revision;
        let candidate = self
            .host
            .build(next.value, revision, Some(&current), false)
            .await
            .inspect_err(|_| {
                self.rejected.store(revision, Ordering::Release);
            })?;
        self.activate(candidate, &mut guard).await;
        Ok(())
    }

    async fn activate(&self, next: Snapshot, maintenance: &mut Option<Maintenance>) {
        let next = Arc::new(next);
        let previous = self.active.swap(next.clone());
        previous.runtime.supersede(&next.runtime);
        if previous.document.retention != next.document.retention {
            *maintenance = self.host.maintenance(&next.document);
        }
        self.rejected.store(0, Ordering::Release);
        self.host
            .discard(Some(&previous.document), &next.document)
            .await;
    }
}

/// Select exactly one snapshot for each new request, even if the session
/// itself predates the latest configuration change.
#[derive(Clone)]
pub struct Session {
    manager: Manager,
    entrance: Arc<Entrance>,
    client_ip: Option<std::net::IpAddr>,
    mount: Option<Arc<Mount>>,
}

impl Session {
    /// Recorded in the exchange log.
    pub fn from_client(mut self, ip: Option<std::net::IpAddr>) -> Self {
        self.client_ip = ip;
        self
    }

    /// Only this provider serves the session.
    pub fn at(mut self, mount: Option<Arc<Mount>>) -> Self {
        self.mount = mount;
        self
    }

    fn current(&self) -> crate::engine::execution::Session {
        self.manager.instance.active.load().runtime.bind(
            self.entrance.clone(),
            self.client_ip,
            self.mount.clone(),
        )
    }
}

impl Gateway for Session {
    async fn execute(&self, call: Call) -> std::result::Result<Reply, Error> {
        self.current().execute(call).await
    }
    async fn connect(&self, connect: Connect) -> std::result::Result<Connection, Error> {
        self.current()
            .connect_with(connect, Some(self.manager.clone()))
            .await
    }
}
