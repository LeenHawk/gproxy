//! Gateway execution. Hosts publish an immutable runtime and bind a
//! session to the authenticated entrance, never to an incoming organization header.
mod background;
mod bridge;
mod catalog;
mod control;
mod conversation;
mod count;
pub mod endpoint;
mod exchange;
mod history;
mod interaction;
mod managed;
mod operations;
mod probe;
pub(super) use managed::responses_files;
pub(super) use thinking::strip as strip_thinking;
mod records;
mod resources;
mod responses_socket;
mod run;
mod session;
mod thinking;
mod upload;
mod vault;

pub use endpoint::Endpoint;
pub(crate) use operations::{Table, excluding, rows};
pub use probe::ModelTest;
pub use session::{Entrance, Session};

use super::{Capture, LogWriter, Target, accounting::Accounting, capture::now_ms, routing::Router};
use crate::{
    Error, Route,
    billing::Identity,
    cache::Cache,
    observability::{self as obs, CaptureConfig, Record, Redactor, Side},
    rewrite::Rules,
    scheduler::{self, policy::Policy},
    store::Store,
};
use std::{
    collections::HashMap,
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone)]
pub struct Logging {
    pub writer: LogWriter,
    pub config: CaptureConfig,
    pub trace: bool,
    pub redactor: Redactor,
}

#[derive(Clone)]
pub struct Config {
    pub default: Policy,
    pub strategies: HashMap<String, Policy>,
    pub rewrites: Rules,
    pub deadline: Duration,
    /// How long native resource IDs and stored Responses turns stay usable.
    pub resource_ttl: Duration,
    /// Gateway base URL with any mount prefix stripped by the host.
    pub upload_base_url: Option<url::Url>,
    pub attempts: NonZeroU32,
    pub provider_limits: HashMap<String, crate::config::ProviderTimeouts>,
    pub max_exchanges: NonZeroU32,
    /// Maximum bytes per framed record.
    pub event_limit: usize,
    /// Bounded request JSON needed for aliasing, ownership, conversions or
    /// history.
    pub document_limit: usize,
    pub upload_limit: usize,
    /// Responses buffered for the same reasons or for edits.
    pub response_limit: usize,
    pub stream_idle: Duration,
}

impl Config {
    fn idle_for(&self, provider: &str) -> Duration {
        self.provider_limits
            .get(provider)
            .and_then(|cap| cap.stream_idle_secs)
            .map_or(self.stream_idle, |n| {
                self.stream_idle.min(Duration::from_secs(n.get().into()))
            })
    }
    async fn dispatch<T, E>(
        &self,
        provider: &str,
        request: impl std::future::Future<Output = Result<T, E>>,
        timeout: impl FnOnce() -> E,
    ) -> Result<T, E> {
        match self
            .provider_limits
            .get(provider)
            .and_then(|cap| cap.deadline_secs)
        {
            None => request.await,
            Some(n) => tokio::time::timeout(Duration::from_secs(n.get().into()), request)
                .await
                .unwrap_or_else(|_| Err(timeout())),
        }
    }

    pub fn new(default: Policy) -> Self {
        Self {
            default,
            strategies: HashMap::new(),
            rewrites: Rules::default(),
            deadline: Duration::from_secs(120),
            resource_ttl: Duration::from_secs(86400),
            upload_base_url: None,
            attempts: NonZeroU32::new(3).unwrap(),
            provider_limits: HashMap::new(),
            max_exchanges: NonZeroU32::new(16).unwrap(),
            event_limit: 32 * 1024 * 1024,
            document_limit: 50 * 1024 * 1024,
            upload_limit: 512 * 1024 * 1024,
            response_limit: 256 * 1024 * 1024,
            stream_idle: Duration::from_secs(120),
        }
    }
}

pub struct Runtime {
    files: Option<crate::file::Operator>,
    store: Store,
    cache: Arc<dyn Cache>,
    accounting: Arc<Accounting>,
    router: Router,
    providers: HashMap<String, Arc<dyn Endpoint>>,
    routes: HashMap<String, Arc<Table>>,
    config: Config,
    scheduler: Arc<scheduler::Runtime>,
    sealing: Arc<tokio::sync::OnceCell<[u8; 32]>>,
    logs: Option<Logging>,
    tokenizers: crate::TokenizerManager,
    retired: AtomicBool,
    // Ongoing work in unchanged scopes keeps the same signal across revisions.
    global: Arc<AtomicBool>,
    organizations: HashMap<String, Arc<AtomicBool>>,
}

impl Runtime {
    /// Pass a router from [`Router::reload`] to keep the measured load and
    /// first token times of the runtime this one replaces.
    pub fn new(
        store: Store,
        cache: Arc<dyn Cache>,
        accounting: Arc<Accounting>,
        router: Router,
        providers: HashMap<String, Arc<dyn Endpoint>>,
        config: Config,
    ) -> Result<Self, Error> {
        config
            .default
            .validate_expressions()
            .map_err(Error::Policy)?;
        for policy in config.strategies.values() {
            policy.validate_expressions().map_err(Error::Policy)?;
        }
        let routes = router
            .providers()
            .filter_map(|provider| {
                let endpoint = providers.get(&provider.id)?;
                let (table, _) =
                    Table::compile(endpoint.as_ref(), provider.upstream_models(), None);
                Some((provider.id.clone(), Arc::new(table)))
            })
            .collect();
        Ok(Self::compiled(
            store, cache, accounting, router, providers, routes, config, None,
        ))
    }

    /// The configuration compiler already checked every expression.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compiled(
        store: Store,
        cache: Arc<dyn Cache>,
        accounting: Arc<Accounting>,
        router: Router,
        providers: HashMap<String, Arc<dyn Endpoint>>,
        routes: HashMap<String, Arc<Table>>,
        config: Config,
        previous: Option<&Self>,
    ) -> Self {
        Self {
            files: None,
            store,
            cache,
            accounting,
            router,
            providers,
            routes,
            config,
            scheduler: previous.map(|r| r.scheduler.clone()).unwrap_or_default(),
            sealing: previous.map(|r| r.sealing.clone()).unwrap_or_default(),
            logs: None,
            tokenizers: Default::default(),
            retired: Default::default(),
            global: Default::default(),
            organizations: HashMap::new(),
        }
    }

    /// Private object storage for retained upload bodies. Without an operator
    /// small objects are retained in the caller-scoped cache.
    pub fn with_files(mut self, files: crate::file::Operator) -> Self {
        self.files = Some(files);
        self
    }

    pub fn with_tokenizers(mut self, tokenizers: crate::TokenizerManager) -> Self {
        self.tokenizers = tokenizers;
        self
    }

    pub fn with_logging(mut self, logs: Logging) -> Self {
        self.logs = Some(logs);
        self
    }
    pub(crate) fn provider(&self, id: &str) -> Option<(Arc<dyn Endpoint>, Arc<Table>)> {
        Some((
            self.providers.get(id)?.clone(),
            self.routes.get(id)?.clone(),
        ))
    }

    pub fn router(&self) -> &Router {
        &self.router
    }

    pub(crate) fn inherit(
        &mut self,
        previous: &Self,
        changed: &std::collections::BTreeSet<String>,
    ) {
        self.global = previous.global.clone();
        self.organizations = previous.organizations.clone();
        for org in changed {
            self.organizations.insert(org.clone(), Default::default());
        }
    }

    pub(crate) fn supersede(&self, next: &Self) {
        self.retired.store(true, Ordering::Release);
        if !Arc::ptr_eq(&self.global, &next.global) {
            self.global.store(true, Ordering::Release);
        }
        for (org, flag) in &self.organizations {
            if !next
                .organizations
                .get(org)
                .is_some_and(|f| Arc::ptr_eq(flag, f))
            {
                flag.store(true, Ordering::Release);
            }
        }
    }

    fn signal(&self, identity: &Identity) -> &Arc<AtomicBool> {
        identity
            .organization_id
            .as_deref()
            .and_then(|id| self.organizations.get(id))
            .unwrap_or(&self.global)
    }

    pub(crate) fn set_organizations<'a>(&mut self, ids: impl Iterator<Item = &'a str>) {
        for id in ids {
            self.organizations.entry(id.to_owned()).or_default();
        }
    }

    fn current(&self) -> Result<(), Error> {
        if self.retired.load(Ordering::Acquire) {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    /// Tool calls to MCP servers are recorded like model calls.
    pub(crate) fn record_tool(
        &self,
        identity: &Identity,
        client_ip: Option<std::net::IpAddr>,
        started: web_time::SystemTime,
        describe: impl FnOnce(&mut Record),
    ) -> Option<Capture> {
        let logs = self.logs.as_ref()?;
        let started = started
            .duration_since(web_time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let mut record = Record::new(
            new_id(),
            Side::Downstream,
            super::access::attribution(identity),
            obs::Exchange::Http(Default::default()),
            started,
        );
        record.client_ip = client_ip.map(|ip| ip.to_string());
        describe(&mut record);
        logs.writer
            .capture(logs.config, record, Vec::new(), logs.redactor.clone())
    }

    fn capture(
        &self,
        identity: &Identity,
        route: &Route,
        id: &str,
        client_ip: Option<std::net::IpAddr>,
        attempt: Option<(&str, u32)>,
    ) -> Option<Capture> {
        let logs = self.logs.as_ref()?;
        let side = if attempt.is_some() {
            Side::Upstream
        } else {
            Side::Downstream
        };
        if !logs.config.side(side).enabled() {
            return None;
        }
        let exchange = match route.operation.transport() {
            crate::protocol::Transport::WebSocket => obs::Exchange::WebSocket {
                handshake: Default::default(),
                close_code: None,
            },
            _ => obs::Exchange::Http(Default::default()),
        };
        let mut record = Record::new(
            id,
            side,
            super::access::attribution(identity),
            exchange,
            now_ms(),
        );
        record.operation = Some(route.operation.kind().as_str().into());
        record.model.clone_from(&route.model);
        record.client_ip = client_ip.map(|ip| ip.to_string());
        let links = match attempt {
            Some((parent, ordinal)) => {
                record.attempt = Some(obs::Attempt {
                    id: id.into(),
                    ordinal,
                });
                vec![parent.to_owned()]
            }
            None => Vec::new(),
        };
        if logs.trace {
            record = record.with_trace();
        }
        logs.writer
            .capture(logs.config, record, links, logs.redactor.clone())
    }
}

pub(super) fn new_id() -> String {
    // Random boot namespace and a process-wide counter keep per-unit ID
    // allocation independent of the operating system's random device.
    use std::sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    };
    static BOOT: LazyLock<u64> =
        LazyLock::new(|| getrandom::u64().expect("gateway entropy unavailable"));
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{:016x}{:016x}",
        *BOOT,
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
