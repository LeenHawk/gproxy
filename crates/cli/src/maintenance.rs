//! Updates and restarts of this executable from the console.
use crate::{
    Result,
    announcements::Announcements,
    config::{Config, Restart},
    secrets,
    update::{self, Channel, Update},
};
use futures_util::{FutureExt, future::BoxFuture};
use gproxy_axum::operator::maintenance::{
    Announcement, Build, Maintenance, MaintenanceState, MasterKeySource, UpdateChannel,
    UpdateOffer, UpdatePhase, UpdateProgress, UpdateRefusal,
};
use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{sync::Notify, time};

#[derive(Clone)]
pub struct Executable(Arc<Inner>);

struct Inner {
    path: PathBuf,
    refusal: Option<UpdateRefusal>,
    restart_mode: Restart,
    data_dir: PathBuf,
    channel: Channel,
    manifest_url: Option<String>,
    automatic: bool,
    check_interval: Option<Duration>,
    external_key: bool,
    announcements: Announcements,
    work: Mutex<Work>,
    restart: Notify,
}

#[derive(Default)]
struct Work {
    offer: Option<Arc<Update>>,
    progress: Option<UpdateProgress>,
    replaced: bool,
    restarting: bool,
    error: Option<String>,
}

impl From<UpdateChannel> for Channel {
    fn from(channel: UpdateChannel) -> Self {
        match channel {
            UpdateChannel::Release => Self::Release,
            UpdateChannel::Beta => Self::Beta,
            UpdateChannel::Dev => Self::Dev,
            UpdateChannel::Alpha => Self::Alpha,
        }
    }
}

/// The message of a request error only names its last step.
fn reason(error: &(dyn Error + 'static)) -> String {
    let causes = std::iter::successors(error.source(), |cause| (*cause).source());
    causes.fold(error.to_string(), |text, cause| format!("{text}: {cause}"))
}

fn offered(channel: Channel) -> UpdateChannel {
    match channel {
        Channel::Release => UpdateChannel::Release,
        Channel::Beta => UpdateChannel::Beta,
        Channel::Dev => UpdateChannel::Dev,
        Channel::Alpha => UpdateChannel::Alpha,
    }
}

fn described(update: &Update) -> UpdateOffer {
    UpdateOffer {
        channel: offered(update.channel()),
        version: update.version().to_owned(),
    }
}

fn refusal(path: &Path) -> Option<UpdateRefusal> {
    let contained = ["/.dockerenv", "/run/.containerenv"]
        .iter()
        .any(|file| Path::new(file).exists())
        || env::var_os("KUBERNETES_SERVICE_HOST").is_some();
    if contained {
        return Some(UpdateRefusal::Container);
    }
    let packaged = (path.starts_with("/usr") && !path.starts_with("/usr/local"))
        || path.starts_with("/nix/store")
        || path.starts_with("/snap")
        || path
            .components()
            .any(|part| part.as_os_str() == "Cellar" || part.as_os_str() == "WindowsApps");
    if packaged {
        return Some(UpdateRefusal::Package);
    }
    let folder = path.parent()?;
    tempfile::NamedTempFile::new_in(folder)
        .is_err()
        .then_some(UpdateRefusal::ReadOnly)
}

impl Executable {
    /// The path is resolved now, because it is gone once the file was replaced.
    pub fn gateway(config: &Config) -> Result<Self> {
        match env::current_exe().and_then(|path| path.canonicalize()) {
            Ok(path) => Self::new(refusal(&path), config.update_restart, path, config),
            Err(error) => {
                tracing::warn!(%error, "cannot find the running executable");
                Self::new(
                    Some(UpdateRefusal::ReadOnly),
                    Restart::Never,
                    PathBuf::new(),
                    config,
                )
            }
        }
    }

    /// The desktop app installs from its native menu.
    pub fn desktop(config: &Config) -> Result<Self> {
        Self::new(
            Some(UpdateRefusal::Desktop),
            Restart::Never,
            PathBuf::new(),
            config,
        )
    }

    fn new(
        refusal: Option<UpdateRefusal>,
        restart_mode: Restart,
        path: PathBuf,
        config: &Config,
    ) -> Result<Self> {
        let channel = match &config.update_channel {
            Some(name) => Channel::parse(name)?,
            None => Channel::default(),
        };
        Ok(Self(Arc::new(Inner {
            path,
            refusal,
            restart_mode,
            data_dir: config.data_dir.clone(),
            channel,
            manifest_url: config.update_manifest_url.clone(),
            automatic: config.update_automatic,
            check_interval: config.update_check_interval,
            external_key: config.master_key.is_set(),
            announcements: Announcements::default(),
            work: Mutex::default(),
            restart: Notify::new(),
        })))
    }

    pub fn hook(&self) -> Arc<dyn Maintenance> {
        Arc::new(self.clone())
    }

    pub async fn restart_requested(&self) {
        self.0.restart.notified().await;
    }

    /// Runs until the gateway stops. A new version is logged once.
    pub async fn watch_updates(&self) {
        let Some(interval) = self.0.check_interval else {
            return std::future::pending().await;
        };
        let mut reported = None;
        while !self.0.work().replaced {
            match self.check(offered(self.0.channel)).await {
                Ok(Some(offer)) => {
                    if reported.as_ref() != Some(&offer.version) {
                        tracing::info!(version = offer.version, "a new version is available");
                    }
                    if self.0.automatic {
                        self.install_now(&offer.version).await;
                    }
                    reported = Some(offer.version);
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(error, "cannot check for updates"),
            }
            time::sleep(interval).await;
        }
        std::future::pending().await
    }

    async fn install_now(&self, version: &str) {
        match self.begin(version) {
            Ok(offer) => self.0.clone().apply(offer).await,
            Err(reason) => tracing::warn!(reason, "cannot install the update"),
        }
        if self.0.work().replaced
            && self.0.restarts()
            && let Err(reason) = self.restart()
        {
            tracing::warn!(reason, "cannot restart");
        }
    }

    pub fn restarting(&self) -> bool {
        self.0.work().restarting
    }

    /// Run the file at the old path with the same arguments. On Unix the
    /// process keeps its ID, so a service manager sees no exit.
    pub fn run_again(&self) -> Result<()> {
        if self.0.restart_mode == Restart::Supervisor {
            tracing::info!("exiting for the supervisor to restart");
            std::process::exit(42);
        }
        let mut command = Command::new(&self.0.path);
        command.args(env::args_os().skip(1));
        tracing::info!(executable = %self.0.path.display(), "restarting");
        #[cfg(unix)]
        return Err(std::os::unix::process::CommandExt::exec(&mut command).into());
        #[cfg(windows)]
        {
            command.spawn()?;
            Ok(())
        }
    }
}

impl Executable {
    fn begin(&self, version: &str) -> std::result::Result<Arc<Update>, String> {
        self.0.replaceable()?;
        let mut work = self.0.idle()?;
        let offer = work
            .offer
            .clone()
            .filter(|update| update.version() == version)
            .ok_or("this build is not the one that was offered, check again")?;
        work.error = None;
        work.progress = Some(UpdateProgress {
            phase: UpdatePhase::Downloading,
            received: 0,
            total: 0,
        });
        Ok(offer)
    }
}

impl Inner {
    fn restarts(&self) -> bool {
        self.restart_mode != Restart::Never
    }

    async fn apply(self: Arc<Self>, offer: Arc<Update>) {
        let result = self.update(&offer).await;
        let mut work = self.work();
        work.progress = None;
        match result {
            Ok(()) => {
                tracing::info!(version = offer.version(), "the update is installed");
                work.replaced = true;
                work.offer = None;
            }
            Err(error) => {
                tracing::warn!(%error, "update failed");
                work.error = Some(reason(error.as_ref()));
            }
        }
    }

    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn idle(&self) -> std::result::Result<MutexGuard<'_, Work>, String> {
        let work = self.work();
        if work.progress.is_some() {
            return Err("an update is being installed".into());
        }
        if work.restarting {
            return Err("the gateway is restarting".into());
        }
        Ok(work)
    }

    fn replaceable(&self) -> std::result::Result<(), String> {
        match self.refusal {
            Some(_) => Err("this gateway cannot replace its executable".into()),
            None => Ok(()),
        }
    }

    async fn update(&self, update: &Update) -> Result<()> {
        let package = update
            .download_with(update::EDITION, ".zip", |received, total| {
                self.work().progress = Some(UpdateProgress {
                    phase: UpdatePhase::Downloading,
                    received,
                    total,
                });
            })
            .await?;
        if let Some(progress) = &mut self.work().progress {
            progress.phase = UpdatePhase::Installing;
        }
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || update::install(&path, &package, "gproxy")).await?
    }
}

impl Maintenance for Executable {
    fn state(&self) -> MaintenanceState {
        let work = self.0.work();
        MaintenanceState {
            build: Build {
                version: env!("CARGO_PKG_VERSION").into(),
                commit: option_env!("GPROXY_BUILD_COMMIT")
                    .filter(|commit| !commit.is_empty())
                    .map(Into::into),
                channel: Some(offered(self.0.channel)),
            },
            refusal: self.0.refusal,
            restart: self.0.restarts(),
            rollback: self.0.refusal.is_none() && update::previous(&self.0.path).is_file(),
            replaced: work.replaced,
            master_key: Some(match self.0.external_key {
                true => MasterKeySource::Environment,
                false => MasterKeySource::File,
            }),
            offer: work.offer.as_deref().map(described),
            progress: work.progress.clone(),
            error: work.error.clone(),
        }
    }

    fn check(
        &self,
        channel: UpdateChannel,
    ) -> BoxFuture<'_, std::result::Result<Option<UpdateOffer>, String>> {
        async move {
            let found = update::check(channel.into(), self.0.manifest_url.as_deref())
                .await
                .map_err(|error| reason(error.as_ref()))?
                .map(Arc::new);
            let offer = found.as_deref().map(described);
            self.0.work().offer = found;
            Ok(offer)
        }
        .boxed()
    }

    fn install(&self, version: &str) -> std::result::Result<(), String> {
        let offer = self.begin(version)?;
        tokio::spawn(self.0.clone().apply(offer));
        Ok(())
    }

    fn rollback(&self) -> BoxFuture<'_, std::result::Result<(), String>> {
        async move {
            self.0.replaceable()?;
            self.0.idle()?.progress = Some(UpdateProgress {
                phase: UpdatePhase::Installing,
                received: 0,
                total: 0,
            });
            let this = self.0.clone();
            tokio::task::spawn_blocking(move || {
                let result = update::rollback(&this.path);
                let mut work = this.work();
                work.progress = None;
                work.replaced |= result.is_ok();
                result.map_err(|error| error.to_string())
            })
            .await
            .map_err(|error| error.to_string())?
        }
        .boxed()
    }

    fn restart(&self) -> std::result::Result<(), String> {
        if !self.0.restarts() {
            return Err("this gateway cannot restart itself".into());
        }
        self.0.idle()?.restarting = true;
        self.0.restart.notify_one();
        Ok(())
    }

    fn rotate_master_key(&self) -> std::result::Result<(), String> {
        if self.0.external_key {
            return Err("GPROXY_MASTER_KEY sets the master key".into());
        }
        drop(self.0.idle()?);
        secrets::next_master_key(&self.0.data_dir)
            .map_err(|error| format!("cannot write the new master key: {error}"))?;
        match self.0.restarts() {
            true => self.restart(),
            false => Ok(()),
        }
    }

    fn announcements(&self) -> BoxFuture<'_, Vec<Announcement>> {
        self.0.announcements.read().boxed()
    }
}
