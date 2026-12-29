use super::{Document, Network, Preview, Provider, Result, Snapshot};
use crate::{
    Seal, TokenizerManager,
    cache::Cache,
    engine::{
        LogWriter, Maintenance,
        execution::{Endpoint, Logging, Runtime, Table},
    },
    file::Operator,
    management::ManagementError,
    observability::Redactor,
    store::{LogStore, Store},
};
use futures_util::future::BoxFuture;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroU64,
    sync::Arc,
};

/// Profiles are trusted host settings. The document only contains references.
/// Build a detached endpoint without changing the active provider set.
/// Implementations resolve current credentials at dispatch, including rotation.
pub trait EndpointFactory: Send + Sync {
    /// Prebuilt transports have no support for gateway-controlled network settings.
    fn network<'a>(
        &'a self,
        document: &'a Document,
        previous: Option<&'a Snapshot>,
    ) -> BoxFuture<'a, Result<Arc<Network>>> {
        Box::pin(async move {
            if document.network != Default::default()
                || document.providers.iter().any(|p| {
                    p.network.is_some() || p.credentials.iter().any(|c| c.network.is_some())
                })
            {
                return Err(invalid("network", "this host supplies prebuilt clients"));
            }
            Ok(previous.map(|s| s.network.clone()).unwrap_or_default())
        })
    }
    /// Bring a document of an earlier version to its present form. Runs once per
    /// document, before it is compiled or shown.
    fn normalize<'a>(&'a self, _document: &'a mut Document) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Delete stored settings that `document` does not use. With a previous
    /// document, only those that it used, because the others may be drafts.
    fn discard<'a>(
        &'a self,
        _previous: Option<&'a Document>,
        _document: &'a Document,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn configured<'a>(
        &'a self,
        provider: &'a Provider,
        _network: &'a Network,
    ) -> BoxFuture<'a, Result<Arc<dyn Endpoint>>> {
        self.build(provider)
    }
    fn build<'a>(&'a self, provider: &'a Provider) -> BoxFuture<'a, Result<Arc<dyn Endpoint>>>;
}

/// A factory for hosts with prebuilt clients and channels.
#[derive(Default)]
pub struct Registry {
    channels: HashMap<String, BTreeMap<Option<String>, Arc<dyn Endpoint>>>,
}

impl Registry {
    pub fn register(
        &mut self,
        channel: String,
        profile: Option<String>,
        endpoint: Arc<dyn Endpoint>,
    ) {
        self.channels
            .entry(channel)
            .or_default()
            .insert(profile, endpoint);
    }
}

impl EndpointFactory for Registry {
    fn build<'a>(&'a self, provider: &'a Provider) -> BoxFuture<'a, Result<Arc<dyn Endpoint>>> {
        Box::pin(async move {
            self.channels
                .get(&provider.channel)
                .and_then(|m| m.get(&provider.profile))
                .cloned()
                .ok_or_else(|| {
                    invalid(
                        format!("providers.{}.profile", provider.id),
                        "unknown channel or profile",
                    )
                })
        })
    }
}

pub struct Logs {
    pub store: LogStore,
    pub writer: LogWriter,
    pub redactor: Redactor,
    pub maintenance_interval_secs: NonZeroU64,
}

/// Host resources survive configuration changes. Neither database URLs nor
/// secret material belong in a revision or a management response.
pub struct Host {
    pub store: Store,
    pub cache: Arc<dyn Cache>,
    pub endpoints: Arc<dyn EndpointFactory>,
    pub logs: Option<Logs>,
    /// Copies of uploads. None keeps them in a private directory for temporary
    /// files until the instance is closed.
    pub file_storage: Option<Operator>,
    pub tokenizer_storage: Option<Operator>,
    /// Encrypts issued keys and the access token for vocabulary downloads.
    pub seal: Option<Arc<dyn Seal>>,
    pub poll_interval_secs: NonZeroU64,
}

fn invalid(field: impl Into<String>, reason: &str) -> ManagementError {
    ManagementError::InvalidField {
        field: field.into(),
        reason: reason.to_owned(),
    }
}

/// Readable by this user only, deleted when dropped.
pub(super) fn temporary() -> std::io::Result<(tempfile::TempDir, Operator)> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("gproxy-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let dir = builder.tempdir()?;
    let path = dir.path().to_str().ok_or(std::io::ErrorKind::InvalidData)?;
    let files = crate::file::filesystem(path).map_err(std::io::Error::other)?;
    Ok((dir, files))
}

impl Host {
    pub fn new(store: Store, cache: Arc<dyn Cache>, endpoints: Arc<dyn EndpointFactory>) -> Self {
        Self {
            store,
            cache,
            endpoints,
            logs: None,
            file_storage: None,
            tokenizer_storage: None,
            seal: None,
            poll_interval_secs: NonZeroU64::new(30).unwrap(),
        }
    }

    pub(super) fn maintenance(&self, doc: &Document) -> Option<Maintenance> {
        let logs = self.logs.as_ref()?;
        let r = doc.retention;
        if r.records_secs.is_none()
            && r.bodies_secs.is_none()
            && r.max_body_bytes.is_none()
            && r.usage_secs.is_none()
            && r.abandoned_after_secs.is_none()
        {
            return None;
        }
        Some(Maintenance::spawn(
            logs.store.clone(),
            self.cache.clone(),
            r,
            logs.maintenance_interval_secs,
        ))
    }

    pub(super) async fn discard(&self, previous: Option<&Document>, document: &Document) {
        if let Err(error) = self.endpoints.discard(previous, document).await {
            tracing::warn!(%error, "unused connections and proxies not deleted");
        }
    }

    pub(super) async fn normalize(&self, document: &mut Document) -> Result<()> {
        document.merge_network_bindings()?;
        document.normalize_clients()?;
        self.endpoints.normalize(document).await
    }

    pub(super) async fn build(
        &self,
        mut document: Document,
        revision: i64,
        previous: Option<&Snapshot>,
        publishing: bool,
    ) -> Result<Snapshot> {
        self.normalize(&mut document).await?;
        document.accounting.rules.revision = revision as u64;
        let compiled = document.compile(revision, previous.map(|s| s.runtime.router()))?;
        let enabled = || document.providers.iter().filter(|p| p.enabled);
        let old: BTreeMap<_, _> = previous
            .into_iter()
            .flat_map(|s| s.document.providers.iter())
            .filter(|p| p.enabled)
            .map(|p| (&p.id, p))
            .collect();
        // A deleted credential is already excluded by supply. Keep a stored
        // document loadable so the operator can repair it. Check new references
        // before publication without fetching secrets.
        if publishing {
            let known: HashSet<&str> = previous
                .into_iter()
                .flat_map(|s| s.document.mcp_credentials())
                .collect();
            let mut credentials: Vec<_> = enabled()
                .filter(|p| {
                    old.get(&p.id)
                        .is_none_or(|prev| prev.credentials != p.credentials)
                })
                .flat_map(|p| p.credentials.iter().map(|c| c.id.as_str()))
                .collect();
            credentials.extend(document.mcp_credentials().filter(|id| !known.contains(id)));
            let versions = self.store.credential_versions(&credentials).await?;
            if let Some(id) = credentials
                .into_iter()
                .find(|id| !versions.contains_key(*id))
            {
                return Err(invalid(
                    format!("credentials.{id}"),
                    "credential unavailable",
                ));
            }
        }
        let network = self.endpoints.network(&document, previous).await?;
        let mut endpoints = HashMap::new();
        let mut routes = HashMap::new();
        for provider in enabled() {
            let reused = previous
                .filter(|s| {
                    Arc::ptr_eq(&network, &s.network)
                        && old.get(&provider.id).copied() == Some(provider)
                })
                .and_then(|s| s.runtime.provider(&provider.id));
            let (endpoint, table) = match reused {
                Some(reused) => reused,
                None => {
                    let endpoint = self.endpoints.configured(provider, &network).await?;
                    let (table, problem) = Table::compile(
                        endpoint.as_ref(),
                        provider.upstream_models(),
                        provider.operation_routes.as_ref(),
                    );
                    if let Some(problem) = problem {
                        let field =
                            format!("providers.{}.operation_routes.{}", provider.id, problem.key);
                        // A stored document stays loadable. The route has no
                        // upstream until the operator repairs it.
                        if publishing && old.get(&provider.id).copied() != Some(provider) {
                            return Err(invalid(field, problem.reason));
                        }
                        tracing::warn!(field, reason = problem.reason, "operation unavailable");
                    }
                    (endpoint, Arc::new(table))
                }
            };
            routes.insert(provider.id.clone(), table);
            endpoints.insert(provider.id.clone(), endpoint);
        }
        let tokenizers = match previous {
            Some(s) if s.document.tokenizers == document.tokenizers => s.tokenizers.clone(),
            Some(s) if self.tokenizer_storage.is_some() => {
                s.tokenizers.configured(document.tokenizers.clone())
            }
            _ => TokenizerManager::sealed(
                document.tokenizers.clone(),
                self.tokenizer_storage.clone(),
                self.seal.clone(),
            )
            .map_err(|_| invalid("tokenizers", "tokenizer storage unavailable"))?,
        };
        if publishing && previous.is_none_or(|s| s.document.tokenizers != document.tokenizers) {
            tokenizers.check(&document.tokenizers).await?;
        }
        let files = self.file_storage.clone();
        let files = files.ok_or(ManagementError::Unavailable)?;
        let accounting = compiled.accounting;
        let mut runtime = Runtime::compiled(
            self.store.clone(),
            self.cache.clone(),
            accounting.clone(),
            compiled.router,
            endpoints,
            routes,
            compiled.execution,
            files,
            previous.map(|s| s.runtime.as_ref()),
        );
        runtime = runtime.with_tokenizers(tokenizers.clone());
        if let Some(previous) = previous {
            let impact = super::impact::Impact::between(&previous.document, &document);
            if !impact.global {
                runtime.inherit(&previous.runtime, &impact.organizations);
            }
        }
        runtime.set_organizations(
            document
                .accounting
                .rules
                .delegations
                .iter()
                .map(|d| d.organization.as_str()),
        );
        if document.capture.downstream.enabled() || document.capture.upstream.enabled() {
            let logs = self
                .logs
                .as_ref()
                .ok_or_else(|| invalid("capture", "no log writer configured on this host"))?;
            runtime = runtime.with_logging(Logging {
                writer: logs.writer.clone(),
                config: document.capture,
                trace: document.trace,
                redactor: logs.redactor.clone().with_names(&document.redaction),
            });
        }
        Ok(Snapshot {
            network,
            revision,
            document,
            runtime: Arc::new(runtime),
            accounting,
            tokenizers,
        })
    }
}

impl Snapshot {
    /// What another document would change, without checking it.
    pub fn compare(&self, next: &Document) -> Preview {
        Preview::between(self, next)
    }
}

impl Preview {
    pub(super) fn between(snapshot: &Snapshot, next: &Document) -> Self {
        let mut old: BTreeMap<_, _> = snapshot
            .document
            .providers
            .iter()
            .map(|p| (&p.id, p))
            .collect();
        let mut added = Vec::new();
        let mut changed = Vec::new();
        for provider in &next.providers {
            match old.remove(&provider.id) {
                None => added.push(provider.id.clone()),
                Some(current) if current != provider => changed.push(provider.id.clone()),
                _ => (),
            }
        }
        let enabled = || next.providers.iter().filter(|p| p.enabled);
        let impact = super::impact::Impact::between(&snapshot.document, next);
        Self {
            changed_sections: impact.sections,
            global: impact.global,
            affected_organizations: impact.organizations.into_iter().collect(),
            base_revision: snapshot.revision,
            added,
            changed,
            removed: old.into_keys().cloned().collect(),
            enabled_providers: enabled().count(),
            credentials: enabled().map(|p| p.credentials.len()).sum(),
        }
    }
}
