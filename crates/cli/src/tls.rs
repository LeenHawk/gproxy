//! HTTPS of `gproxy-tls` with the settings of this host.
use crate::{
    Result,
    args::{self, flag, list, text},
    config::Config,
};
use futures_util::future::BoxFuture;
use gproxy::{
    cache::{Cache, Version},
    standard::Credentials,
};
use gproxy_axum::{
    Server,
    operator::{
        Operator,
        https::{Https, HttpsCertificate, HttpsChallenge, HttpsChange, HttpsSettings, HttpsState},
    },
};
use gproxy_tls::{Challenge, Handle, Managed, Storage};
pub use gproxy_tls::{Settings, Tls};
use std::{
    io,
    net::SocketAddr,
    str::FromStr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

fn number<T: FromStr>(value: Option<String>, name: &str, default: T) -> Result<T> {
    text(value).map_or(Ok(default), |value| {
        let parsed = value.parse();
        parsed.map_err(|_| format!("{name} is not a valid number").into())
    })
}

pub fn merge(file: Settings, options: args::Tls) -> Result<Settings> {
    let tls = Settings {
        names: list(options.tls_names).unwrap_or(file.names),
        cert: text(options.tls_cert).map(Into::into).or(file.cert),
        key: text(options.tls_key).map(Into::into).or(file.key),
        challenge: match text(options.tls_challenge).as_deref() {
            None => file.challenge,
            Some("http") => Challenge::Http,
            Some("tls") => Challenge::Tls,
            Some(_) => return Err("tls-challenge must be http or tls".into()),
        },
        http_port: number(options.tls_http_port, "tls-http-port", file.http_port)?,
        cloudflare_token: text(options.tls_cloudflare_token).or(file.cloudflare_token),
        dns_command: text(options.tls_dns_command)
            .map(Into::into)
            .or(file.dns_command),
        dns_wait_secs: number(options.tls_dns_wait, "tls-dns-wait", file.dns_wait_secs)?,
        staging: flag(options.tls_staging, "tls-staging")?.unwrap_or(file.staging),
        directory: file.directory,
    };
    tls.check()
}

const LOCK: &str = "tls";

/// The database, which encrypts, and the cache of all instances.
struct Vault {
    credentials: Credentials,
    cache: Arc<dyn Cache>,
    lease: Mutex<Option<Version>>,
}

impl Vault {
    fn lease(&self) -> MutexGuard<'_, Option<Version>> {
        self.lease.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Storage for Vault {
    fn load<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move { Ok(self.credentials.document(name).await?) })
    }

    fn save<'a>(&'a self, name: &'a str, text: String) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { Ok(self.credentials.save_document(name, &text).await?) })
    }

    fn lock(&self, ttl: Duration) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let lease = self.cache.acquire_lease(LOCK, ttl).await?;
            let held = lease.is_some();
            *self.lease() = lease;
            Ok(held)
        })
    }

    fn unlock(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let lease = self.lease().take();
            if let Some(lease) = lease
                && let Err(error) = self.cache.release_permit(LOCK, lease).await
            {
                tracing::warn!(%error, "the lock for certificates expires later");
            }
        })
    }
}

/// Reads the stored settings before there is a listener.
pub struct Host {
    storage: Arc<Vault>,
}

impl Host {
    pub fn new(credentials: Credentials, cache: Arc<dyn Cache>) -> Self {
        let storage = Arc::new(Vault {
            credentials,
            cache,
            lease: Mutex::default(),
        });
        Self { storage }
    }

    /// The address that the certificate is for.
    pub async fn url(&self, config: &Config) -> Result<Option<String>> {
        match config.tls_url() {
            None => gproxy_tls::stored_url(&*self.storage, config.port).await,
            url => Ok(url),
        }
    }

    /// `base` is the public address, if there is one.
    pub async fn open(
        self,
        config: &Config,
        base: Option<&str>,
        address: SocketAddr,
    ) -> Result<Tls> {
        // Behind a port mapping only the public address has the right port.
        let port = base
            .and_then(|base| url::Url::parse(base).ok())
            .filter(|url| url.scheme() == "https")
            .and_then(|url| url.port_or_known_default())
            .unwrap_or(address.port());
        Tls::open(config.tls.clone(), self.storage, config.host, port).await
    }
}

pub fn manage(operator: Operator, tls: &Tls, address: SocketAddr) -> Operator {
    let port = address.port();
    let handle = tls.handle();
    operator.with_https(Arc::new(Hook { handle, port }))
}

struct Hook {
    handle: Handle,
    port: u16,
}

fn given(challenge: HttpsChallenge) -> Challenge {
    match challenge {
        HttpsChallenge::Http => Challenge::Http,
        HttpsChallenge::Tls => Challenge::Tls,
    }
}

fn shown(challenge: Challenge) -> HttpsChallenge {
    match challenge {
        Challenge::Http => HttpsChallenge::Http,
        Challenge::Tls => HttpsChallenge::Tls,
    }
}

impl Hook {
    async fn read(&self) -> Result<HttpsState> {
        let host = self.handle.settings();
        let fixed = self.handle.fixed();
        let settings = if host.cert.is_some() {
            HttpsSettings::Files
        } else if fixed {
            HttpsSettings::Request {
                names: host.names.clone(),
                challenge: shown(host.challenge),
                cloudflare: host.cloudflare_token.is_some(),
                staging: host.staging,
            }
        } else {
            match self.handle.managed().await? {
                Managed::Off => HttpsSettings::Off,
                Managed::Upload { .. } => HttpsSettings::Upload,
                Managed::Request {
                    names,
                    challenge,
                    cloudflare_token,
                    staging,
                } => HttpsSettings::Request {
                    names,
                    challenge: shown(challenge),
                    cloudflare: cloudflare_token.is_some(),
                    staging,
                },
            }
        };
        let status = self.handle.status();
        Ok(HttpsState {
            fixed,
            port: self.port,
            http_port: host.http_port,
            dns_command: host.dns_command.is_some(),
            settings,
            certificate: self.handle.certificate().map(|details| HttpsCertificate {
                names: details.names,
                issuer: details.issuer,
                not_before_ms: details.not_before_ms,
                not_after_ms: details.not_after_ms,
            }),
            requesting: status.requesting,
            error: status.error,
            retry_at_ms: status.retry_at_ms,
        })
    }

    async fn write(&self, change: HttpsChange) -> Result<()> {
        let managed = match change {
            HttpsChange::Off => Managed::Off,
            HttpsChange::Upload { chain, key } => Managed::Upload { chain, key },
            HttpsChange::Request {
                names,
                challenge,
                cloudflare_token,
                staging,
            } => Managed::Request {
                names,
                challenge: given(challenge),
                cloudflare_token: match cloudflare_token {
                    None => match self.handle.managed().await? {
                        Managed::Request {
                            cloudflare_token, ..
                        } => cloudflare_token,
                        _ => None,
                    },
                    token => text(token),
                },
                staging,
            },
        };
        self.handle.change(managed).await
    }
}

impl Https for Hook {
    fn state(&self) -> BoxFuture<'_, std::result::Result<HttpsState, String>> {
        Box::pin(async { self.read().await.map_err(|error| error.to_string()) })
    }

    fn change(&self, change: HttpsChange) -> BoxFuture<'_, std::result::Result<(), String>> {
        Box::pin(async { self.write(change).await.map_err(|error| error.to_string()) })
    }

    fn retry(&self) {
        self.handle.retry();
    }
}

pub fn serve<S: Future<Output = ()> + Send + 'static>(
    server: Server,
    tls: &Tls,
    shutdown: S,
) -> impl Future<Output = io::Result<()>> + use<S> {
    server.serve_on(tls.wrap(), shutdown)
}
