//! HTTPS with a certificate of Let's Encrypt, which is requested and renewed here,
//! or with one from files.
#![forbid(unsafe_code)]

mod acme;
mod dns;
mod files;
mod listener;
mod shared;

pub use listener::TlsListener;
pub use shared::{Details, Handle, Managed, Status, Storage, stored_url};

use acme::Acme;
use files::Files;
use instant_acme::{ChallengeType, Identifier, LetsEncrypt};
use serde::{Deserialize, Serialize};
use shared::{Plan, Shared};
use std::{
    convert::Infallible, error, fmt::Display, io, net::IpAddr, path::PathBuf, sync::Arc,
    time::Duration,
};
use tokio::net::TcpListener;

const RETRY: Duration = Duration::from_secs(60);

pub type Result<T> = std::result::Result<T, Box<dyn error::Error + Send + Sync>>;

fn context<E: Display>(what: &'static str) -> impl FnOnce(E) -> String {
    move |error| format!("{what}: {error}")
}

/// How names are validated that DNS does not cover.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Challenge {
    #[default]
    Http,
    Tls,
}

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Domains, `*.` before one for its subdomains, and public IP addresses.
    pub names: Vec<String>,
    /// Use this certificate chain and private key instead of requesting one. Both
    /// are PEM files and are read again when they change.
    pub cert: Option<PathBuf>,
    pub key: Option<PathBuf>,
    pub challenge: Challenge,
    /// Port 80 of every name has to lead here for the `http` challenge.
    pub http_port: u16,
    pub cloudflare_token: Option<String>,
    /// Called with `add` or `remove`, the name of the TXT record and its value.
    pub dns_command: Option<PathBuf>,
    /// How long new records take to reach the name servers.
    pub dns_wait_secs: u64,
    /// Use the staging environment, whose certificates no client trusts.
    pub staging: bool,
    /// Another ACME server, for tests.
    pub directory: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            cert: None,
            key: None,
            challenge: Challenge::Http,
            http_port: 80,
            cloudflare_token: None,
            dns_command: None,
            dns_wait_secs: 30,
            staging: false,
            directory: None,
        }
    }
}

impl Settings {
    /// Bring the names to the form in which they are requested.
    pub fn check(mut self) -> Result<Self> {
        if self.cert.is_some() != self.key.is_some() {
            return Err("tls needs both cert and key, or neither".into());
        }
        if self.cloudflare_token.is_some() && !self.decides() {
            return Err("tls needs names for cloudflare_token".into());
        }
        if self.cloudflare_token.is_some() && self.dns_command.is_some() {
            return Err("tls takes cloudflare_token or dns_command, not both".into());
        }
        let mut names = Vec::new();
        for name in &self.names {
            let name = self.name(name)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        self.names = names;
        Ok(self)
    }

    /// Whether they ask for HTTPS, instead of only saying how to get there.
    pub fn decides(&self) -> bool {
        !self.names.is_empty() || self.cert.is_some()
    }

    fn name(&self, name: &str) -> Result<String> {
        let name = name.trim().trim_matches(['[', ']']);
        if let Ok(address) = name.parse::<IpAddr>() {
            let address = address.to_canonical();
            if self.cert.is_none() && self.directory.is_none() && !is_public(address) {
                return Err(format!("tls: {address} is not a public address").into());
            }
            return Ok(address.to_string());
        }
        let (prefix, domain) = match name.strip_prefix("*.") {
            Some(_) if self.cert.is_none() && !self.uses_dns() => {
                return Err(format!("tls: {name} needs cloudflare_token or dns_command").into());
            }
            Some(domain) => ("*.", domain),
            None => ("", name),
        };
        match url::Host::parse(domain.trim_end_matches('.')) {
            Ok(url::Host::Domain(domain)) if domain.contains('.') && !domain.contains('*') => {
                Ok(format!("{prefix}{domain}"))
            }
            _ => Err(format!("tls: {name:?} is neither a domain nor an IP address").into()),
        }
    }

    pub fn uses_dns(&self) -> bool {
        self.cloudflare_token.is_some() || self.dns_command.is_some()
    }

    fn identifiers(&self) -> Vec<Identifier> {
        let identifier = |name: &String| match name.parse() {
            Ok(address) => Identifier::Ip(address),
            Err(_) => Identifier::Dns(name.clone()),
        };
        self.names.iter().map(identifier).collect()
    }

    fn uses_http(&self) -> bool {
        self.challenge == Challenge::Http && (!self.uses_dns() || self.has_address())
    }

    fn kind(&self, identifier: &Identifier) -> ChallengeType {
        match (identifier, self.challenge) {
            (Identifier::Dns(_), _) if self.uses_dns() => ChallengeType::Dns01,
            (_, Challenge::Http) => ChallengeType::Http01,
            (_, Challenge::Tls) => ChallengeType::TlsAlpn01,
        }
    }

    fn has_address(&self) -> bool {
        self.names.iter().any(|name| name.parse::<IpAddr>().is_ok())
    }

    fn directory(&self) -> &str {
        match (&self.directory, self.staging) {
            (Some(directory), _) => directory,
            (None, true) => LetsEncrypt::Staging.url(),
            (None, false) => LetsEncrypt::Production.url(),
        }
    }

    /// The address of the first name that is one.
    pub fn url(&self, port: u16) -> Option<String> {
        let name = self.names.iter().find(|name| !name.starts_with('*'))?;
        let host = match name.contains(':') {
            true => format!("[{name}]"),
            false => name.clone(),
        };
        Some(match port {
            443 => format!("https://{host}"),
            _ => format!("https://{host}:{port}"),
        })
    }
}

fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || ip.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000,
    }
}

enum Source {
    /// Nothing happens until the settings change.
    Idle,
    Files(Files),
    Acme(Box<Acme>),
}

struct Started {
    plan: Plan,
    source: Source,
}

pub struct Tls {
    shared: Arc<Shared>,
    started: Result<Started>,
}

impl Tls {
    /// `settings` of the host win over those in the storage if they name a
    /// certificate. An error in them is fatal. Plain HTTP is redirected to `port`.
    pub async fn open(
        settings: Settings,
        storage: Arc<dyn Storage>,
        host: IpAddr,
        port: u16,
    ) -> Result<Self> {
        let shared = Arc::new(Shared::new(settings, storage, host, port));
        let started = start(&shared).await;
        if shared.fixed() {
            return Ok(Self {
                started: Ok(started?),
                shared,
            });
        }
        Ok(Self { shared, started })
    }

    pub fn handle(&self) -> Handle {
        Handle(self.shared.clone())
    }

    /// Turns a TCP listener into one that serves the current certificate, or
    /// plain HTTP while HTTPS is off.
    pub fn wrap(&self) -> impl FnOnce(TcpListener) -> io::Result<TlsListener> + Send + use<> {
        let certificate = self.shared.certificate.clone();
        move |listener| TlsListener::new(listener, certificate)
    }

    /// Keeps the certificate current and follows the settings.
    pub async fn run(self) -> Infallible {
        let Self {
            shared,
            mut started,
        } = self;
        loop {
            let result = match started {
                Ok(Started { plan, source }) => work(&shared, plan, source).await,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                tracing::error!(%error, "HTTPS is not ready");
                shared.failed(error.to_string(), Some(RETRY));
                shared.pause(RETRY).await;
            }
            started = start(&shared).await;
        }
    }
}

async fn start(shared: &Arc<Shared>) -> Result<Started> {
    let plan = shared.plan().await?;
    let certificate = &shared.certificate;
    if matches!(plan, Plan::Off) {
        certificate.disable();
        shared.settled();
        return Ok(Started {
            plan,
            source: Source::Idle,
        });
    }
    certificate.enable(shared.fixed());
    let source = match &plan {
        Plan::Off => Source::Idle,
        Plan::Upload { chain, key } => {
            certificate.replace(chain, key)?;
            shared.settled();
            Source::Idle
        }
        Plan::Files { cert, key } => {
            Source::Files(Files::open(cert, key, certificate.clone()).await?)
        }
        Plan::Request(settings) => {
            let acme = Acme::open(shared.clone(), settings.clone()).await?;
            Source::Acme(Box::new(acme))
        }
    };
    Ok(Started { plan, source })
}

/// Until the settings change.
async fn work(shared: &Shared, plan: Plan, source: Source) -> Result<()> {
    match source {
        Source::Idle => shared.changed(&plan).await,
        Source::Files(files) => match files.run().await {},
        Source::Acme(acme) => acme.run(&plan).await?,
    }
    Ok(())
}
