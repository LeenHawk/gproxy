//! What the listener, the renewal and the management have in common.
use crate::{
    Challenge, Result, Settings,
    listener::{self, Certificate},
};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::{
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Notify, time};
use x509_parser::{extensions::GeneralName, parse_x509_certificate};

const SETTINGS: &str = "tls.settings";
/// How soon this instance sees what another one was told.
const LOOK: Duration = Duration::from_secs(60);

/// Keeps secrets for all instances.
pub trait Storage: Send + Sync {
    fn load<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<String>>>;
    fn save<'a>(&'a self, name: &'a str, text: String) -> BoxFuture<'a, Result<()>>;
    /// False if another instance holds the lock.
    fn lock(&self, ttl: Duration) -> BoxFuture<'_, Result<bool>>;
    fn unlock(&self) -> BoxFuture<'_, ()>;
}

/// Settings that can change while the host runs.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum Managed {
    #[default]
    Off,
    Request {
        names: Vec<String>,
        challenge: Challenge,
        cloudflare_token: Option<String>,
        staging: bool,
    },
    Upload {
        chain: String,
        key: String,
    },
}

#[derive(PartialEq)]
pub enum Plan {
    Off,
    Files { cert: PathBuf, key: PathBuf },
    Upload { chain: String, key: String },
    Request(Settings),
}

#[derive(Clone, Default)]
pub struct Status {
    pub requesting: bool,
    pub error: Option<String>,
    pub retry_at_ms: Option<i64>,
}

/// Of the certificate in use.
pub struct Details {
    pub names: Vec<String>,
    pub issuer: String,
    pub not_before_ms: i64,
    pub not_after_ms: i64,
}

pub struct Shared {
    settings: Settings,
    pub storage: Arc<dyn Storage>,
    pub host: IpAddr,
    pub port: u16,
    pub certificate: Certificate,
    status: Mutex<Status>,
    notify: Notify,
}

impl Shared {
    pub fn new(settings: Settings, storage: Arc<dyn Storage>, host: IpAddr, port: u16) -> Self {
        Self {
            settings,
            storage,
            host,
            port,
            certificate: Certificate::default(),
            status: Mutex::default(),
            notify: Notify::new(),
        }
    }

    /// Whether the host decides, and not the storage.
    pub fn fixed(&self) -> bool {
        self.settings.decides()
    }

    async fn managed(&self) -> Result<Managed> {
        match self.storage.load(SETTINGS).await? {
            Some(text) => Ok(serde_json::from_str(&text)?),
            None => Ok(Managed::Off),
        }
    }

    pub async fn plan(&self) -> Result<Plan> {
        match (&self.settings.cert, &self.settings.key) {
            (Some(cert), Some(key)) => {
                return Ok(Plan::Files {
                    cert: cert.clone(),
                    key: key.clone(),
                });
            }
            _ if self.fixed() => return Ok(Plan::Request(self.settings.clone())),
            _ => {}
        }
        self.combine(self.managed().await?)
    }

    /// The host adds what must not be changed from the outside.
    fn combine(&self, managed: Managed) -> Result<Plan> {
        Ok(match managed {
            Managed::Off => Plan::Off,
            Managed::Upload { chain, key } => Plan::Upload { chain, key },
            Managed::Request {
                names,
                challenge,
                cloudflare_token,
                staging,
            } => {
                if names.is_empty() {
                    return Err("at least one name is needed".into());
                }
                let mut settings = self.settings.clone();
                if cloudflare_token.is_some() {
                    settings.dns_command = None;
                }
                settings.names = names;
                settings.challenge = challenge;
                settings.cloudflare_token = cloudflare_token;
                settings.staging = staging;
                Plan::Request(settings.check()?)
            }
        })
    }

    /// Returns when the plan is another one, or someone asked to try again.
    pub async fn changed(&self, seen: &Plan) {
        loop {
            tokio::select! {
                () = self.notify.notified() => return,
                () = time::sleep(LOOK) => {}
            }
            if !self.fixed() && self.plan().await.is_ok_and(|plan| plan != *seen) {
                return;
            }
        }
    }

    pub async fn pause(&self, duration: Duration) {
        tokio::select! {
            () = self.notify.notified() => {}
            () = time::sleep(duration) => {}
        }
    }

    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn requesting(&self) {
        *self.status() = Status {
            requesting: true,
            ..Status::default()
        };
    }

    pub fn settled(&self) {
        *self.status() = Status::default();
    }

    pub fn failed(&self, error: String, retry: Option<Duration>) {
        let at = retry.map(|retry| SystemTime::now() + retry);
        let at = at.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        *self.status() = Status {
            requesting: false,
            error: Some(error),
            retry_at_ms: at.map(|at| at.as_millis() as i64),
        };
    }
}

/// Management of a running listener.
#[derive(Clone)]
pub struct Handle(pub(crate) Arc<Shared>);

impl Handle {
    pub fn fixed(&self) -> bool {
        self.0.fixed()
    }

    /// Those of the host.
    pub fn settings(&self) -> &Settings {
        &self.0.settings
    }

    pub async fn managed(&self) -> Result<Managed> {
        self.0.managed().await
    }

    pub fn status(&self) -> Status {
        self.0.status().clone()
    }

    pub fn certificate(&self) -> Option<Details> {
        let leaf = self.0.certificate.leaf()?;
        let (_, certificate) = parse_x509_certificate(&leaf).ok()?;
        let alternatives = certificate.subject_alternative_name().ok().flatten();
        let names = alternatives.map_or_else(Vec::new, |extension| {
            let names = extension.value.general_names.iter();
            names.filter_map(name).collect()
        });
        let validity = certificate.validity();
        Some(Details {
            names,
            issuer: certificate.issuer().to_string(),
            not_before_ms: validity.not_before.timestamp() * 1000,
            not_after_ms: validity.not_after.timestamp() * 1000,
        })
    }

    /// Refuses what could not work. The rest shows in the status.
    pub async fn change(&self, managed: Managed) -> Result<()> {
        if self.fixed() {
            return Err("the configuration of the host decides".into());
        }
        let managed = match (self.0.combine(managed.clone())?, managed) {
            (Plan::Upload { chain, key }, managed) => {
                listener::check(&chain, &key)?;
                managed
            }
            (
                Plan::Request(settings),
                Managed::Request {
                    challenge,
                    cloudflare_token,
                    staging,
                    ..
                },
            ) => Managed::Request {
                names: settings.names,
                challenge,
                cloudflare_token,
                staging,
            },
            (_, managed) => managed,
        };
        let text = serde_json::to_string(&managed)?;
        self.0.storage.save(SETTINGS, text).await?;
        self.0.settled();
        self.0.notify.notify_one();
        Ok(())
    }

    pub fn retry(&self) {
        self.0.notify.notify_one();
    }
}

fn name(name: &GeneralName<'_>) -> Option<String> {
    match name {
        GeneralName::DNSName(name) => Some((*name).to_owned()),
        GeneralName::IPAddress(bytes) => match bytes.len() {
            4 => <[u8; 4]>::try_from(*bytes)
                .ok()
                .map(|ip| IpAddr::from(ip).to_string()),
            _ => <[u8; 16]>::try_from(*bytes)
                .ok()
                .map(|ip| IpAddr::from(ip).to_string()),
        },
        _ => None,
    }
}

/// The address the stored settings lead to.
pub async fn stored_url(storage: &dyn Storage, port: u16) -> Result<Option<String>> {
    let Some(text) = storage.load(SETTINGS).await? else {
        return Ok(None);
    };
    let Managed::Request { names, .. } = serde_json::from_str(&text)? else {
        return Ok(None);
    };
    let settings = Settings {
        names,
        ..Settings::default()
    };
    Ok(settings.url(port))
}
