//! What a host offers for replacing and restarting its own executable.
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The routes answer without this hook too, and then say that the host manages
/// the version.
pub trait Maintenance: Send + Sync {
    fn state(&self) -> MaintenanceState;
    fn check(&self, channel: UpdateChannel) -> BoxFuture<'_, Result<Option<UpdateOffer>, String>>;
    /// Install the build that the last check offered, if it is this version.
    fn install(&self, version: &str) -> Result<(), String>;
    /// Exchange the executable for the one before the last replacement.
    fn rollback(&self) -> BoxFuture<'_, Result<(), String>>;
    fn restart(&self) -> Result<(), String>;
    /// Generate another master key. It takes effect with the next start, which
    /// this requests if the host can restart.
    fn rotate_master_key(&self) -> Result<(), String>;
    fn announcements(&self) -> BoxFuture<'_, Vec<Announcement>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum UpdateChannel {
    Release,
    Beta,
    Dev,
    Alpha,
}

/// Who replaces the executable if the gateway cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum UpdateRefusal {
    Host,
    Package,
    Container,
    Desktop,
    ReadOnly,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Build {
    pub version: String,
    pub commit: Option<String>,
    pub channel: Option<UpdateChannel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum UpdatePhase {
    Downloading,
    Installing,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UpdateProgress {
    pub phase: UpdatePhase,
    pub received: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum MasterKeySource {
    File,
    Environment,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MaintenanceState {
    pub build: Build,
    /// None if this gateway can replace its executable.
    pub refusal: Option<UpdateRefusal>,
    pub restart: bool,
    pub rollback: bool,
    /// The executable was replaced and runs after the next restart.
    pub replaced: bool,
    /// None if the host keeps it elsewhere.
    pub master_key: Option<MasterKeySource>,
    /// What the last check found.
    pub offer: Option<UpdateOffer>,
    pub progress: Option<UpdateProgress>,
    /// Why the last installation failed.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UpdateOffer {
    pub channel: UpdateChannel,
    /// The commit on the dev channel.
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum AnnouncementSeverity {
    Info,
    Warning,
    Critical,
}

/// A signed notice of the publisher that applies to this build.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Announcement {
    pub id: String,
    pub severity: AnnouncementSeverity,
    pub published_at: String,
    /// By language. There is always `en`.
    pub content: BTreeMap<String, AnnouncementText>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AnnouncementText {
    pub title: String,
    pub body: String,
}

/// The state without a hook.
pub(super) fn unmanaged() -> MaintenanceState {
    MaintenanceState {
        build: Build {
            version: env!("CARGO_PKG_VERSION").into(),
            commit: None,
            channel: None,
        },
        refusal: Some(UpdateRefusal::Host),
        restart: false,
        rollback: false,
        replaced: false,
        master_key: None,
        offer: None,
        progress: None,
        error: None,
    }
}
