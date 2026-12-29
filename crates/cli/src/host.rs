//! Assembles the shared resources, serves them and runs periodic upkeep.
use crate::{
    Result, bootstrap,
    config::{Config, without_version},
    context, migrate, secrets, storage,
    tls::Tls,
};
use gproxy::{
    cache::{Cache, MemoryCache, RedisCache, RedisOptions},
    config::{Document, EndpointFactory, Host, Logs, Manager},
    engine::{
        LogWriter,
        settlement::{self, Resolution},
    },
    file,
    metering::Metric,
    observability::Redactor,
    standard::{Channels, Credentials},
    store::{LogStore, Store, UsageQuery, ledger::Unit},
};
use gproxy_axum::{
    Api, CustomConsole, Listener,
    oauth::OAuth,
    operator::{Operator, maintenance::Maintenance},
};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::oneshot,
    task::{JoinHandle, JoinSet},
    time,
};

/// In-flight requests get this long to finish after a stop signal.
const DRAIN: Duration = Duration::from_secs(30);

const NO_PUBLIC_URL: &str =
    "public_base_url is not set. Sign-in with OAuth is off until it is set and gproxy restarts";

struct Opened {
    channels: Arc<Channels>,
    manager: Manager,
    credentials: Credentials,
    admin_token: String,
    logs: LogStore,
    memory: Option<MemoryCache>,
    log_writer: JoinHandle<()>,
}

fn private_dir(path: &Path) -> Result<PathBuf> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(path)
        .and_then(|()| fs::canonicalize(path))
        .map_err(|e| format!("cannot create {}: {e}", path.display()).into())
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| "data_dir must be valid UTF-8".into())
}

fn sqlite_url(data_dir: &Path, dsn: &str) -> Result<String> {
    let file = dsn.strip_prefix("sqlite://").unwrap_or(dsn);
    let file = file.split_once('?').map_or(file, |(file, _)| file);
    let path = data_dir.join(file);
    let text = utf8(&path)?;
    if text.contains(['?', '#', '%']) {
        return Err("the path of a SQLite database must not contain '?', '#' or '%'".into());
    }
    // SQLite gives its journal files the mode of the database.
    match secrets::create(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("cannot create {text}: {e}").into()),
    }
    Ok(format!("sqlite://{text}"))
}

async fn open(config: &Config) -> Result<Opened> {
    let data_dir = private_dir(&config.data_dir)?;
    let database = match config.dsn.as_deref() {
        Some(url) if migrate::is_postgres(url) => url.to_owned(),
        dsn => sqlite_url(&data_dir, dsn.unwrap_or("gproxy.db"))?,
    };
    // Errors of a configured database may quote its URL.
    let store = Store::connect(&database).await.map_err(|error| {
        if config.dsn.is_some() {
            "cannot open the configured database, check dsn".into()
        } else {
            context("open database")(error)
        }
    })?;
    let _pg_guard = store
        .bootstrap_lock()
        .await
        .map_err(context("bootstrap lock"))?;
    let _sqlite_lock = {
        if let Some(sqlite_path) = database.strip_prefix("sqlite:") {
            let raw = sqlite_path.strip_prefix("//").unwrap_or(sqlite_path);
            let path_part = raw.split_once('?').map(|(p, _)| p).unwrap_or(raw);
            if !path_part.is_empty() && path_part != ":memory:" && !path_part.contains(":memory:") {
                let lock_path = format!("{}.init.lock", path_part);
                let f = std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .open(&lock_path)
                    .map_err(|_| -> Box<dyn std::error::Error + Send + Sync> {
                        "cannot open init lock file".into()
                    })?;
                f.try_lock()
                    .map_err(|_| -> Box<dyn std::error::Error + Send + Sync> {
                        "another process is initialising the database".into()
                    })?;
                Some(f)
            } else {
                None
            }
        } else {
            None
        }
    };

    // Its future is large, and few databases need it.
    Box::pin(migrate::upgrade(config, &data_dir, &database)).await?;
    store
        .sync_schema()
        .await
        .map_err(context("create schema"))?;

    // A published database belongs to its administrators. Joining it must not
    // import credentials, create users or issue keys.
    let fresh = store
        .config_revision()
        .await
        .map_err(context("read configuration"))?
        == 0;
    let key = secrets::master_key(&data_dir, config.master_key, fresh)?;
    let credentials = Credentials::new(store.clone(), key.current);
    let previous = key
        .previous
        .map(|previous| Credentials::new(store.clone(), previous));
    if let Some(previous) = &previous {
        let changed = credentials.take_over(previous).await?;
        if changed > 0 {
            tracing::info!(changed, "stored secrets encrypted with the new master key");
        }
    }
    let channels = Channels::new(credentials.clone(), BTreeMap::new())
        .map_err(context("configure channels"))?;
    if fresh {
        channels
            .seed_profiles(config.profiles())
            .await
            .map_err(context("store provider connections"))?;
    } else {
        channels
            .load_profiles()
            .await
            .map_err(context("load provider connections"))?;
    }
    verify_key(&store, &credentials).await?;
    let admin_token = secrets::admin_token(&data_dir, config.admin.token.as_deref(), fresh)?;
    if fresh {
        bootstrap::credentials(config, &store, &credentials).await?;
        let key = config.admin.api_key.as_deref();
        bootstrap::administrator(&store, &credentials, &data_dir, key).await?;
    }
    bootstrap::password(config, &store).await?;

    let (cache, memory): (Arc<dyn Cache>, _) = match &config.redis_url {
        Some(url) => {
            let cache = RedisCache::connect(url, RedisOptions::new("gproxy"))
                .await
                .map_err(|_| "cannot connect to Redis, check redis_url")?;
            (Arc::new(cache), None)
        }
        None => {
            let cache = MemoryCache::default();
            (Arc::new(cache.clone()), Some(cache))
        }
    };

    let [log_files, files, tokenizers] = match &config.s3 {
        Some(s3) => storage::remote(s3, &data_dir).await?,
        None => {
            let open = |name: &Path| -> Result<file::Operator> {
                let dir = private_dir(&data_dir.join(name))?;
                file::filesystem(utf8(&dir)?).map_err(context("open file storage"))
            };
            let files = config.file_storage_dir.as_deref();
            [
                open("logs".as_ref())?,
                open(files.unwrap_or("files".as_ref()))?,
                open("tokenizers".as_ref())?,
            ]
        }
    };
    if let Some(previous) = &previous {
        gproxy::reseal_token(&tokenizers, &credentials, previous)
            .await
            .map_err(context("encrypt the access token for vocabularies"))?;
    }
    key.settle(&data_dir)
        .map_err(context("replace master.key"))?;
    let logs = LogStore::new(store.clone(), log_files);
    let (writer, log_writer) = LogWriter::spawn(
        logs.clone(),
        NonZeroUsize::new(1024).unwrap(),
        64 << 20,
        8 << 20,
    );
    let channels = Arc::new(channels.with_cache(cache.clone()).with_store(store.clone()));
    let mut host = Host::new(store, cache, channels.clone());
    host.logs = Some(Logs {
        store: logs.clone(),
        writer,
        redactor: Redactor::new([admin_token.clone()]),
        maintenance_interval_secs: NonZeroU64::new(300).unwrap(),
    });
    host.file_storage = Some(files);
    host.tokenizer_storage = Some(tokenizers);
    host.seal = Some(Arc::new(credentials.clone()));
    let manager = Manager::open(host, bootstrap::document(config))
        .await
        .map_err(context("load configuration"))?;
    Ok(Opened {
        channels,
        manager,
        credentials,
        admin_token,
        logs,
        memory,
        log_writer,
    })
}

/// Refuse a master key that cannot read what is stored, before it is used to
/// write anything.
async fn verify_key(store: &Store, credentials: &Credentials) -> Result<()> {
    let stored = store
        .all_credential_versions()
        .await
        .map_err(context("list credentials"))?;
    for id in stored.keys() {
        if let Err(error) = credentials.verify(id).await {
            return Err(format!(
                "the master key does not decrypt stored credential {id:?}: \
                 restore the original master.key or GPROXY_MASTER_KEY ({error})"
            )
            .into());
        }
    }
    Ok(())
}

/// The issuer needs a public URL without a path. Other gateways run without
/// OAuth, unless the file lists clients.
async fn oauth(
    config: &Config,
    manager: &Manager,
    operator: &Operator,
    base: Option<&str>,
) -> Result<Option<OAuth>> {
    let Some(base) = base else {
        return match config.oauth_clients.is_empty() {
            true => Ok(None),
            false => Err("oauth_clients need public_base_url beyond loopback".into()),
        };
    };
    let oauth = match OAuth::new(manager.clone(), operator.clone(), format!("{base}/v1")) {
        Ok(oauth) => oauth,
        Err(_) if config.oauth_clients.is_empty() => return Ok(None),
        Err(error) => return Err(context("configure OAuth")(error)),
    };
    oauth
        .seed(&config.oauth_clients)
        .await
        .map_err(context("import OAuth clients"))?;
    Ok(Some(oauth))
}

/// The host configuration wins over what is stored. None if only the clients
/// know the address.
fn base_url(config: &Config, stored: Option<&str>, address: SocketAddr) -> Option<String> {
    let local = address.ip().is_loopback();
    config
        .public_base_url
        .clone()
        .or(stored.map(without_version))
        .or(config.tls_url())
        .or(local.then(|| format!("http://{address}")))
}

async fn close(manager: Manager, log_writer: JoinHandle<()>) {
    drop(manager);
    if time::timeout(Duration::from_secs(10), log_writer)
        .await
        .is_err()
    {
        tracing::warn!("some exchange logs were not written before exit");
    }
}

fn announce(config: &Config) {
    let dir = config.data_dir.display();
    eprintln!("data directory: {dir}");
    if config.data_dir.join("api.key").exists() {
        eprintln!("gateway API key: {dir}/api.key");
    }
    eprintln!("admin token: {dir}/admin.token (unless GPROXY_ADMIN_TOKEN is set)");
}

/// Work on the data directory without serving it.
pub(crate) async fn offline<T>(
    config: &Config,
    work: impl AsyncFnOnce(&Manager, &Channels) -> Result<T>,
) -> Result<T> {
    let opened = open(config).await?;
    let result = work(&opened.manager, &opened.channels).await;
    close(opened.manager, opened.log_writer).await;
    result
}

pub async fn init(config: Config) -> Result<()> {
    let opened = open(&config).await?;
    close(opened.manager, opened.log_writer).await;
    announce(&config);
    Ok(())
}

/// Validate without touching the data directory or the configured services.
pub async fn check(config: Config) -> Result<()> {
    let base = base_url(&config, None, config.listen());
    if base.is_none() {
        eprintln!("note: {NO_PUBLIC_URL}");
    }
    let store = Store::connect("sqlite::memory:")
        .await
        .map_err(context("open scratch database"))?;
    store
        .sync_schema()
        .await
        .map_err(context("create scratch schema"))?;
    let credentials = Credentials::new(store.clone(), [0; 32]);
    let channels = Channels::new(credentials.clone(), config.profiles())
        .map_err(context("configure channels"))?;
    let document = bootstrap::document(&config);
    for provider in &document.providers {
        let endpoint = channels.build(provider).await.map_err(context("channel"))?;
        if endpoint.operations(None).is_empty()
            && provider
                .upstream_models()
                .all(|model| endpoint.operations(Some(model)).is_empty())
        {
            return Err(format!("provider {} has no supported operations", provider.id).into());
        }
    }
    let host = Host::new(store, Arc::new(MemoryCache::default()), Arc::new(channels));
    let manager = Manager::open(host, Default::default())
        .await
        .map_err(context("open scratch configuration"))?;
    let operator = Operator::new(
        manager.clone(),
        credentials,
        bootstrap::ADMIN.into(),
        "0".repeat(64),
    );
    oauth(&config, &manager, &operator, base.as_deref()).await?;
    document
        .compile(1, None)
        .map_err(context("configuration"))?;
    for provider in &config.providers {
        if std::env::var_os(&provider.api_key_env).is_none_or(|value| value.is_empty()) {
            eprintln!(
                "note: {} is unset, needed unless provider {} already has a stored key",
                provider.api_key_env, provider.id
            );
        }
    }
    eprintln!("configuration is valid");
    Ok(())
}

/// Handlers are installed on return, so a failure stops the start.
#[cfg(unix)]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(not(unix))]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "cannot listen for stop signals");
        }
    })
}

/// An accepted video job stops its heartbeat until a caller polls it.
async fn queued_video(store: &Store, unit: &Unit) -> gproxy::store::Result<bool> {
    if unit.operation != "create_video" {
        return Ok(false);
    }
    let query = UsageQuery {
        upstream_id: Some(&unit.id),
        limit: 1,
        ..Default::default()
    };
    Ok(store.usage(query).await?.iter().any(|record| {
        record.usage.video_job_id.is_some()
            && !record.usage.quantities.contains_key(&Metric::Videos)
    }))
}

/// Without provider evidence, work whose instance died is marked unknown:
/// never released, repriced or sent again. Queued video
/// jobs stay pending. Retention is already run by the Manager.
async fn upkeep(store: Store, memory: Option<MemoryCache>) {
    let mut ticks = time::interval(Duration::from_secs(60));
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let now = bootstrap::now_ms();
        let reconciled = settlement::reconcile(&store, now - 300_000, 500, async |unit| {
            Ok(if queued_video(&store, unit).await? {
                Resolution::Pending
            } else {
                Resolution::Unknown("the executing instance stopped before settlement".into())
            })
        })
        .await;
        if let Err(error) = reconciled {
            tracing::warn!(%error, "stale work reconciliation failed");
        }
        if let Err(error) = store.prune_oauth(now).await {
            tracing::warn!(%error, "OAuth cleanup failed");
        }
        if let Err(error) = store.prune_sessions(now).await {
            tracing::warn!(%error, "session cleanup failed");
        }
        if let Err(error) = store.prune_grant_bindings().await {
            tracing::warn!(%error, "grant cleanup failed");
        }
        if let Some(cache) = &memory
            && let Err(error) = cache.purge_expired()
        {
            tracing::warn!(%error, "cache cleanup failed");
        }
    }
}

/// Only enabled providers can schedule refreshes. The channel binding
/// checks ownership before resolving a secret. Maps credentials to profiles.
fn refreshable<'a>(document: &'a Document, channels: &Channels) -> BTreeMap<&'a str, &'a str> {
    let mut due = BTreeMap::new();
    for provider in document.providers.iter().filter(|p| p.enabled) {
        if let Some(name) = provider.profile.as_deref()
            && channels.refreshable(name)
        {
            for credential in &provider.credentials {
                due.insert(credential.id.as_str(), name);
            }
        }
    }
    due
}

/// Refresh expiring tokens ahead of requests. A stop waits for the refreshes in
/// flight, so a rotated refresh token is not lost.
async fn refresh(manager: Manager, channels: Arc<Channels>, mut stop: oneshot::Receiver<()>) {
    // Shorter than the minute before expiry in which a token is due.
    let mut ticks = time::interval(Duration::from_secs(30));
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    // The profile and version of credentials that need no timer. Their secrets
    // are not read again until either changes.
    let mut idle = BTreeMap::<String, (String, i64)>::new();
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => return,
            _ = ticks.tick() => {}
        }
        let snapshot = manager.snapshot();
        let due = refreshable(&snapshot.document, &channels);
        let ids: Vec<&str> = due.keys().copied().collect();
        // Deleted credentials are not listed.
        let live = match manager.store().credential_versions(&ids).await {
            Ok(live) => live,
            Err(error) => {
                tracing::warn!(%error, "cannot list credentials to refresh");
                continue;
            }
        };
        idle.retain(|id, _| live.contains_key(id));
        let mut running = JoinSet::new();
        for (id, name) in due {
            let Some(&version) = live.get(id) else {
                continue;
            };
            if idle
                .get(id)
                .is_some_and(|(profile, seen)| profile == name && *seen == version)
                || snapshot.accounting.credential_policy(id).disabled
            {
                continue;
            }
            if running.len() >= 8
                && let Some(Ok(Some((id, seen)))) = running.join_next().await
            {
                idle.insert(id, seen);
            }
            let (channels, id, name) = (channels.clone(), id.to_owned(), name.to_owned());
            let snapshot = snapshot.clone();
            running.spawn(async move {
                match channels.refresh_due(&snapshot, &name, &id).await {
                    Ok(true) => None,
                    Ok(false) => Some((id, (name, version))),
                    Err(error) => {
                        tracing::warn!(credential = %id, %error, "token refresh failed");
                        None
                    }
                }
            });
        }
        while let Some(done) = running.join_next().await {
            if let Ok(Some((id, seen))) = done {
                idle.insert(id, seen);
            }
        }
    }
}

/// Keep vendor balance polling independent of token refresh and shutdown.
async fn recheck(manager: &Manager, channels: &Channels) {
    let mut ticks = time::interval(Duration::from_secs(30));
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        channels.recheck(manager).await;
    }
}

/// Providers that opt in are asked within a minute, then once per hour.
async fn sync_models(manager: &Manager, channels: &Channels) {
    const EVERY: Duration = Duration::from_secs(3600);
    let mut ticks = time::interval(Duration::from_secs(60));
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut asked = BTreeMap::<String, time::Instant>::new();
    loop {
        ticks.tick().await;
        let snapshot = manager.snapshot();
        let wanted: Vec<&String> = snapshot
            .document
            .providers
            .iter()
            .filter(|provider| provider.enabled && provider.sync_models)
            .map(|provider| &provider.id)
            .collect();
        asked.retain(|id, _| wanted.contains(&id));
        let due: Vec<String> = wanted
            .into_iter()
            .filter(|id| asked.get(*id).is_none_or(|at| at.elapsed() >= EVERY))
            .cloned()
            .collect();
        if due.is_empty() {
            continue;
        }
        channels.sync_models(manager, &due).await;
        asked.extend(due.into_iter().map(|id| (id, time::Instant::now())));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub async fn serve(config: Config) -> Result<()> {
    let executable = crate::maintenance::Executable::gateway(&config)?;
    let instance = start(config, Some(executable.hook())).await?;
    let signal = stop_signal().map_err(context("listen for stop signals"))?;
    let stopped = async {
        tokio::select! {
            () = signal => {}
            () = executable.restart_requested() => {}
            () = executable.watch_updates() => {}
        }
    };
    instance.serve(stopped).await?;
    match executable.restarting() {
        true => executable.run_again(),
        false => Ok(()),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub async fn serve(config: Config) -> Result<()> {
    let instance = start(config, None).await?;
    let signal = stop_signal().map_err(context("listen for stop signals"))?;
    instance.serve(signal).await
}

/// Both hosts own the same gateway, refresh jobs and shutdown sequence.
/// The authorization header is kept in the native host for desktop IPC.
pub struct Instance {
    server: gproxy_axum::Server,
    management: gproxy_axum::Management,
    address: SocketAddr,
    authorization: String,
    channels: Arc<Channels>,
    manager: Manager,
    memory: Option<MemoryCache>,
    log_writer: JoinHandle<()>,
    tls: Option<Tls>,
}

pub async fn start(config: Config, maintenance: Option<Arc<dyn Maintenance>>) -> Result<Instance> {
    let listener = Listener::bind(config.listen())
        .await
        .map_err(|e| format!("cannot listen on {}: {e}", config.listen()))?;
    let address = listener.local_addr().map_err(context("read address"))?;
    let Opened {
        channels,
        manager,
        credentials,
        admin_token,
        logs,
        memory,
        log_writer,
    } = open(&config).await?;
    let stored = manager.snapshot().document.instance.public_url.clone();
    let base = base_url(&config, stored.as_deref(), address);
    if base.is_none() {
        tracing::warn!("{NO_PUBLIC_URL}");
    }
    let tls = match config.tls.clone() {
        Some(settings) => {
            // Behind a port mapping only the public address has the right port.
            let port = base
                .as_deref()
                .and_then(|base| url::Url::parse(base).ok())
                .filter(|url| url.scheme() == "https");
            let port = port.and_then(|url| url.port_or_known_default());
            let port = port.unwrap_or(address.port());
            Some(Tls::open(settings, &config.data_dir, config.host, port).await?)
        }
        None => None,
    };

    let console = CustomConsole::open(config.data_dir.join("console"));
    let authorization = format!("Bearer {admin_token}");
    let mut operator = Operator::new(
        manager.clone(),
        credentials.clone(),
        bootstrap::ADMIN.into(),
        admin_token,
    )
    .with_channels(channels.clone())
    .with_logs(logs);
    operator = operator
        .with_public_url(match (&config.public_base_url, stored) {
            (None, None) => config.tls_url(),
            (url, _) => url.clone(),
        })
        .with_console(console.clone());
    if let Some(hook) = maintenance {
        operator = operator.with_maintenance(hook);
    }
    let mut api = Api::configured(manager.clone())
        .with_services(manager.clone(), channels.clone())
        .with_mcp(manager.clone(), credentials);
    if let Some(oauth) = oauth(&config, &manager, &operator, base.as_deref()).await? {
        operator = operator.with_issuer(oauth.issuer());
        api = oauth.install(api);
    }
    let api = api
        .with_issuers(&operator)
        .with_cors(manager.clone())
        .with_mounts(manager.clone());
    let store = manager.store().clone();
    let management = operator.management();
    let certificate = tls.as_ref().map(Tls::certificate);
    let server = crate::server(
        listener,
        api,
        management.clone(),
        console,
        config.console,
        certificate,
    )
    .with_health(move || {
        let store = store.clone();
        async move {
            matches!(
                time::timeout(Duration::from_secs(2), store.config_revision()).await,
                Ok(Ok(_))
            )
        }
    });
    announce(&config);
    Ok(Instance {
        server,
        management,
        address,
        authorization,
        channels,
        manager,
        memory,
        log_writer,
        tls,
    })
}

impl Instance {
    pub fn authorization(&self) -> &str {
        &self.authorization
    }
    pub fn management(&self) -> gproxy_axum::Management {
        self.management.clone()
    }
    pub fn address(&self) -> SocketAddr {
        self.address
    }
    pub async fn serve(self, signalled: impl Future<Output = ()>) -> Result<()> {
        let Self {
            server,
            management,
            address,
            authorization,
            channels,
            manager,
            memory,
            log_writer,
            tls,
        } = self;
        drop((management, authorization));
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = server.serve(async move {
            let _ = stopped.await;
        });
        let shutdown = async {
            signalled.await;
            let _ = stop.send(());
            time::sleep(DRAIN).await;
        };
        tracing::info!(%address, "gproxy is serving");
        let (halt, halted) = oneshot::channel();
        let mut refresher = tokio::spawn(refresh(manager.clone(), channels.clone(), halted));
        let certificates = async {
            match tls {
                Some(tls) => tls.run().await,
                None => std::future::pending().await,
            }
        };
        let result = tokio::select! {
            result = serving => result.map_err(context("serve")),
            () = shutdown => {
                tracing::warn!("closing connections still open after the drain period");
                Ok(())
            }
            () = upkeep(manager.store().clone(), memory) => Ok(()),
            result = certificates => result,
            () = recheck(&manager, &channels) => Ok(()),
            () = sync_models(&manager, &channels) => Ok(()),
        };
        let _ = halt.send(());
        // A token request gives up after 10 seconds.
        if time::timeout(Duration::from_secs(15), &mut refresher)
            .await
            .is_err()
        {
            refresher.abort();
            tracing::warn!("a token refresh did not finish before exit");
        }
        close(manager, log_writer).await;
        result
    }
}
