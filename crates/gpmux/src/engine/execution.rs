//! Native gateway execution. Hosts publish an immutable runtime and bind a
//! session to the authenticated entrance, never to an incoming organization header.
pub mod endpoint;
mod exchange;
mod resources;
mod run;
mod session;

pub use endpoint::Endpoint;
pub use run::Steps;
pub use session::{Entrance, Session};

use super::{Capture, LogWriter, Target, accounting::Accounting, capture::now_ms, routing::Router};
use crate::{
    Error, Route,
    billing::Identity,
    cache::Cache,
    convert::{Assessment, ConversionError, Plan},
    observability::{self as obs, CaptureConfig, Record, Redactor, Side},
    protocol::Operation,
    rewrite::Rules,
    scheduler::{self, policy::Policy},
    store::Store,
    transport::{Request, Response},
};
use futures_util::future::BoxFuture;
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Read-only input available to conversions. Streams cannot be consumed in planning.
#[derive(Clone, Copy)]
pub struct Preview<'a> {
    pub headers: &'a http::HeaderMap,
    pub streaming: bool,
    pub body: Option<&'a [u8]>,
}

/// A selected conversion may run prerequisite exchanges before returning
/// its main native request. The reply function owns the reverse mapping state.
pub trait Adapter: Send + Sync {
    fn assess(
        &self,
        route: &Route,
        input: Preview<'_>,
        target: &Target,
        supported: &[Operation],
    ) -> Result<Assessment, ConversionError>;
    fn prepare<'a>(
        &'a self,
        plan: &'a Plan,
        input: Request,
        steps: &'a mut Steps<'_, '_>,
    ) -> BoxFuture<'a, Result<Converted, Error>>;
}

pub struct Converted {
    pub operation: Operation,
    pub request: Request,
    pub response: Box<dyn FnOnce(Response) -> BoxFuture<'static, Result<Response, Error>> + Send>,
}

#[derive(Clone)]
pub struct Logging {
    pub writer: LogWriter,
    pub config: CaptureConfig,
    pub trace: bool,
    pub redactor: Redactor,
}

pub struct Config {
    pub default: Policy,
    pub strategies: HashMap<String, Policy>,
    pub rewrites: Rules,
    pub deadline: Duration,
    pub resource_ttl: Duration,
    pub attempts: NonZeroU32,
    pub max_exchanges: NonZeroU32,
    /// Maximum bytes per framed record.
    pub event_limit: usize,
    /// Bounded JSON needed for aliasing, ownership, or response edits.
    pub document_limit: usize,
    pub stream_idle: Duration,
}

impl Config {
    pub fn new(default: Policy) -> Self {
        Self {
            default,
            strategies: HashMap::new(),
            rewrites: Rules::default(),
            deadline: Duration::from_secs(120),
            resource_ttl: Duration::from_secs(86400),
            attempts: NonZeroU32::new(3).unwrap(),
            max_exchanges: NonZeroU32::new(16).unwrap(),
            event_limit: 4 * 1024 * 1024,
            document_limit: 32 * 1024 * 1024,
            stream_idle: Duration::from_secs(120),
        }
    }
}

/// The host must derive strict bounds from limits it actually enforces.
/// A missing bound refuses the dispatch rather than estimating a reservation.
pub type Bounds = BTreeMap<String, i64>;

pub struct Runtime {
    store: Store,
    cache: Arc<dyn Cache>,
    accounting: Arc<Accounting>,
    router: Router,
    providers: HashMap<String, Arc<dyn Endpoint>>,
    config: Config,
    scheduler: Arc<scheduler::Runtime>,
    conversion: Option<Arc<dyn Adapter>>,
    logs: Option<Logging>,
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
        Ok(Self::compiled(
            store, cache, accounting, router, providers, config, None,
        ))
    }

    /// The configuration compiler already checked every expression.
    pub(crate) fn compiled(
        store: Store,
        cache: Arc<dyn Cache>,
        accounting: Arc<Accounting>,
        router: Router,
        providers: HashMap<String, Arc<dyn Endpoint>>,
        config: Config,
        previous: Option<&Self>,
    ) -> Self {
        Self {
            store,
            cache,
            accounting,
            router,
            providers,
            config,
            scheduler: previous.map(|r| r.scheduler.clone()).unwrap_or_default(),
            conversion: None,
            logs: None,
            retired: Default::default(),
            global: Default::default(),
            organizations: HashMap::new(),
        }
    }

    pub fn with_conversion(mut self, adapter: Arc<dyn Adapter>) -> Self {
        self.conversion = Some(adapter);
        self
    }
    pub fn with_logging(mut self, logs: Logging) -> Self {
        self.logs = Some(logs);
        self
    }
    pub(crate) fn provider(&self, id: &str) -> Option<Arc<dyn Endpoint>> {
        self.providers.get(id).cloned()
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

    fn capture(
        &self,
        identity: &Identity,
        route: &Route,
        id: &str,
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
