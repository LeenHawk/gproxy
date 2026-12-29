//! HTTPS with a certificate of Let's Encrypt, which is requested and renewed here.
mod dns;

use crate::{Result, args, context, secrets};
use args::{flag, list, text};
use gproxy_axum::{Certificate, Challenges, Listener};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, CertificateIdentifier, ChallengeType, Error,
    Identifier, LetsEncrypt, NewAccount, NewOrder, Order, OrderStatus, RetryPolicy,
};
use rcgen::{CertificateParams, CustomExtension, KeyPair};
use serde::{Deserialize, Serialize};
use std::{
    convert::Infallible,
    fs,
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time;
use x509_parser::pem::Pem;

/// Let's Encrypt allows five failed validations per name and hour.
const FIRST_RETRY: Duration = Duration::from_secs(15 * 60);
const LAST_RETRY: Duration = Duration::from_secs(6 * 3600);
const CHECK: Duration = Duration::from_secs(6 * 3600);
const ISSUE: Duration = Duration::from_secs(10 * 60);

/// How names are validated that DNS does not cover.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Challenge {
    #[default]
    Http,
    Tls,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Domains, `*.` before one for its subdomains, and public IP addresses.
    pub names: Vec<String>,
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

fn number<T: std::str::FromStr>(value: Option<String>, name: &str, default: T) -> Result<T> {
    text(value).map_or(Ok(default), |value| {
        let parsed = value.parse();
        parsed.map_err(|_| format!("{name} is not a valid number").into())
    })
}

impl Settings {
    pub fn merge(file: Option<Self>, options: args::Tls) -> Result<Option<Self>> {
        let given = file.is_some();
        let file = file.unwrap_or_default();
        let mut tls = Self {
            names: list(options.tls_names).unwrap_or(file.names),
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
        if tls.names.is_empty() {
            return match given || tls.cloudflare_token.is_some() || tls.dns_command.is_some() {
                true => Err("tls needs at least one name".into()),
                false => Ok(None),
            };
        }
        if tls.cloudflare_token.is_some() && tls.dns_command.is_some() {
            return Err("tls takes cloudflare_token or dns_command, not both".into());
        }
        let mut names = Vec::new();
        for name in &tls.names {
            let name = tls.name(name)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        tls.names = names;
        Ok(Some(tls))
    }

    fn name(&self, name: &str) -> Result<String> {
        let name = name.trim().trim_matches(['[', ']']);
        if let Ok(address) = name.parse::<IpAddr>() {
            let address = address.to_canonical();
            if self.directory.is_none() && !is_public(address) {
                return Err(format!("tls: {address} is not a public address").into());
            }
            return Ok(address.to_string());
        }
        let (prefix, domain) = match name.strip_prefix("*.") {
            Some(_) if !self.uses_dns() => {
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

    fn uses_dns(&self) -> bool {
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

/// One file, so that the certificate and its key are replaced together.
#[derive(Default, Serialize, Deserialize)]
struct Stored {
    directory: String,
    account: Option<serde_json::Value>,
    issued: Option<Issued>,
}

#[derive(Serialize, Deserialize)]
struct Issued {
    names: Vec<String>,
    chain: String,
    key: String,
}

impl Stored {
    fn read(path: &Path, directory: &str) -> Result<Self> {
        let failed = |error: String| format!("{}: {error}", path.display());
        let stored: Self = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| failed(format!("invalid at line {}", error.line())))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(failed(error.to_string()).into()),
        };
        if stored.directory == directory {
            return Ok(stored);
        }
        Ok(Self {
            directory: directory.to_owned(),
            ..Self::default()
        })
    }

    fn write(&self, path: &Path) -> Result<()> {
        let draft = path.with_extension("draft");
        match fs::remove_file(&draft) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let mut file = secrets::create(&draft)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        drop(file);
        Ok(fs::rename(draft, path)?)
    }
}

struct Validity {
    start: i64,
    end: i64,
    id: Option<CertificateIdentifier<'static>>,
}

impl Validity {
    fn of(chain: &str) -> Result<Self> {
        let pem = Pem::iter_from_buffer(chain.as_bytes())
            .next()
            .ok_or("the certificate is empty")??;
        let certificate = pem.parse_x509()?;
        let validity = certificate.validity();
        let der = pem.contents.as_slice().into();
        Ok(Self {
            start: validity.not_before.timestamp(),
            end: validity.not_after.timestamp(),
            id: CertificateIdentifier::try_from(&der)
                .ok()
                .map(CertificateIdentifier::into_owned),
        })
    }

    /// Certificates for a few days are renewed halfway, others when a third is
    /// left.
    fn renewal(&self) -> i64 {
        let lifetime = self.end - self.start;
        match lifetime < 10 * 86400 {
            true => self.start + lifetime / 2,
            false => self.end - lifetime / 3,
        }
    }
}

fn now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub struct Tls {
    settings: Settings,
    path: PathBuf,
    stored: Stored,
    certificate: Certificate,
    challenges: Challenges,
    listener: Option<Listener>,
    /// Where plain HTTP is redirected to.
    port: u16,
}

impl Tls {
    /// `data_dir` has to exist.
    pub async fn open(
        settings: Settings,
        data_dir: &Path,
        host: IpAddr,
        port: u16,
    ) -> Result<Self> {
        let path = data_dir.join("tls.json");
        let stored = Stored::read(&path, settings.directory())?;
        let certificate = Certificate::default();
        if let Some(issued) = &stored.issued {
            certificate
                .replace(&issued.chain, &issued.key)
                .map_err(context("load the stored certificate"))?;
        }
        let listener = match settings.uses_http() {
            true => {
                let address = SocketAddr::new(host, settings.http_port);
                let bound = Listener::bind(address).await;
                Some(bound.map_err(|e| format!("cannot listen on {address} for tls: {e}"))?)
            }
            false => None,
        };
        Ok(Self {
            settings,
            path,
            stored,
            certificate,
            challenges: Challenges::default(),
            listener,
            port,
        })
    }

    pub fn certificate(&self) -> Certificate {
        self.certificate.clone()
    }

    pub async fn run(mut self) -> Result<()> {
        let answers = self.challenges.clone();
        let listener = self.listener.take();
        let port = self.port;
        let plain = async move {
            match listener {
                Some(listener) => answers.serve(listener, port).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            result = plain => result.map_err(context("serve HTTP for tls")),
            never = self.renew() => match never {},
        }
    }

    async fn renew(&mut self) -> Infallible {
        let mut retry = FIRST_RETRY;
        loop {
            let wait = match self.step().await {
                Ok(wait) => {
                    retry = FIRST_RETRY;
                    wait
                }
                Err(error) => {
                    let wait = retry;
                    retry = (retry * 2).min(LAST_RETRY);
                    tracing::error!(%error, retry_secs = wait.as_secs(), "no new certificate");
                    wait
                }
            };
            time::sleep(wait).await;
        }
    }

    /// Returns when to look again.
    async fn step(&mut self) -> Result<Duration> {
        let current = self.stored.issued.as_ref();
        if let Some(issued) = current.filter(|issued| issued.names == self.settings.names) {
            let validity = Validity::of(&issued.chain)?;
            let left = self.renewal(&validity).await - now();
            if left > 0 {
                return Ok(CHECK.min(Duration::from_secs(left as u64)));
            }
        }
        let account = self.account().await?;
        let issued = time::timeout(ISSUE, self.issue(&account)).await;
        // The answers are of no use once the order ended either way.
        self.challenges.clear();
        self.certificate.clear_proofs();
        let issued = issued.map_err(|_| "the order took too long")??;
        self.certificate.replace(&issued.chain, &issued.key)?;
        let days = (Validity::of(&issued.chain)?.end - now()) / 86400;
        tracing::info!(names = ?issued.names, days, "new certificate");
        self.stored.issued = Some(issued);
        // It is in use already. Asking for another one would not help the disk.
        if let Err(error) = self.stored.write(&self.path) {
            tracing::error!(%error, "the certificate could not be stored");
        }
        Ok(Duration::from_secs(60))
    }

    /// The time the server suggests, or a part of the lifetime.
    async fn renewal(&self, validity: &Validity) -> i64 {
        let suggested = async {
            let id = validity.id.as_ref()?;
            let account = self.known_account().await.ok()??;
            let (info, _) = account.renewal_info(id).await.ok()?;
            let window = info.suggested_window;
            let (start, end) = (window.start.unix_timestamp(), window.end.unix_timestamp());
            let mut random = [0; 8];
            getrandom::fill(&mut random).ok()?;
            let span = u64::try_from(end - start).ok()?.max(1);
            Some(start + (u64::from_le_bytes(random) % span) as i64)
        };
        let suggested = time::timeout(Duration::from_secs(60), suggested).await;
        let suggested = suggested.ok().flatten();
        suggested.unwrap_or_else(|| validity.renewal())
    }

    async fn known_account(&self) -> Result<Option<Account>> {
        let Some(stored) = &self.stored.account else {
            return Ok(None);
        };
        let credentials: AccountCredentials = serde_json::from_value(stored.clone())?;
        let account = Account::builder()?.from_credentials(credentials).await?;
        Ok(Some(account))
    }

    async fn account(&mut self) -> Result<Account> {
        if let Some(account) = self.known_account().await? {
            return Ok(account);
        }
        let request = NewAccount {
            contact: &[],
            terms_of_service_agreed: true,
            only_return_existing: false,
        };
        let directory = self.settings.directory().to_owned();
        let (account, credentials) = Account::builder()?
            .create(&request, directory, None)
            .await?;
        self.stored.account = Some(serde_json::to_value(credentials)?);
        self.stored.write(&self.path)?;
        Ok(account)
    }

    async fn issue(&self, account: &Account) -> Result<Issued> {
        let identifiers = self.settings.identifiers();
        let mut request = NewOrder::new(&identifiers);
        // Addresses are certified for six days only.
        if self.settings.has_address() {
            request = request.profile("shortlived");
        }
        let mut order = account.new_order(&request).await?;
        let mut records = dns::Records::new(&self.settings)?;
        let validated = self.validate(&mut order, &mut records).await;
        records.remove().await;
        validated?;
        let key = order.finalize().await?;
        let chain = order.poll_certificate(&patient()).await?;
        Ok(Issued {
            names: self.settings.names.clone(),
            chain,
            key,
        })
    }

    async fn validate(&self, order: &mut Order, records: &mut dns::Records) -> Result<()> {
        let mut authorizations = order.authorizations();
        while let Some(authorization) = authorizations.next().await {
            let mut authorization = authorization?;
            if authorization.status == AuthorizationStatus::Valid {
                continue;
            }
            let identifier = authorization.identifier().identifier.clone();
            let challenge = authorization
                .challenge(self.settings.kind(&identifier))
                .ok_or("the server does not offer the challenge")?;
            let answer = challenge.key_authorization();
            match (&challenge.r#type, &identifier) {
                (ChallengeType::Dns01, Identifier::Dns(domain)) => {
                    records.add(domain, answer.dns_value()).await?;
                }
                (ChallengeType::TlsAlpn01, _) => {
                    self.prove(&identifier, answer.digest().as_ref())?;
                }
                _ => {
                    let answer = answer.as_str().to_owned();
                    self.challenges.insert(challenge.token.clone(), answer);
                }
            }
        }
        if !records.is_empty() {
            time::sleep(Duration::from_secs(self.settings.dns_wait_secs)).await;
        }
        let mut authorizations = order.authorizations();
        while let Some(authorization) = authorizations.next().await {
            let mut authorization = authorization?;
            if authorization.status == AuthorizationStatus::Valid {
                continue;
            }
            let kind = self.settings.kind(authorization.identifier().identifier);
            let mut challenge = authorization
                .challenge(kind)
                .ok_or("the server does not offer the challenge")?;
            challenge.set_ready().await?;
        }
        match order.poll_ready(&patient()).await? {
            OrderStatus::Ready => Ok(()),
            _ => Err(refusal(order).await.into()),
        }
    }

    /// Prepare the self-signed certificate of RFC 8737.
    fn prove(&self, identifier: &Identifier, digest: &[u8]) -> Result<()> {
        let (name, server_name) = match identifier {
            Identifier::Dns(domain) => (domain.clone(), domain.clone()),
            Identifier::Ip(address) => (address.to_string(), reverse(*address)),
            _ => return Err("the server asks for an unknown kind of name".into()),
        };
        let mut params = CertificateParams::new(vec![name])?;
        params.custom_extensions = vec![CustomExtension::new_acme_identifier(digest)];
        let key = KeyPair::generate()?;
        let certificate = params.self_signed(&key)?.pem();
        self.certificate
            .prove(server_name, &certificate, &key.serialize_pem())?;
        Ok(())
    }
}

/// A server name cannot be an address, so RFC 8738 uses the name for reverse
/// lookups.
fn reverse(address: IpAddr) -> String {
    match address {
        IpAddr::V4(ip) => {
            let [a, b, c, d] = ip.octets();
            format!("{d}.{c}.{b}.{a}.in-addr.arpa")
        }
        IpAddr::V6(ip) => {
            let nibbles = ip.octets().into_iter().rev();
            let nibbles = nibbles.map(|byte| format!("{:x}.{:x}.", byte & 15, byte >> 4));
            nibbles.collect::<String>() + "ip6.arpa"
        }
    }
}

fn patient() -> RetryPolicy {
    RetryPolicy::new()
        .initial_delay(Duration::from_secs(1))
        .timeout(Duration::from_secs(120))
}

/// The order itself only says that it is invalid.
async fn refusal(order: &mut Order) -> String {
    let mut reasons = Vec::new();
    let mut authorizations = order.authorizations();
    while let Some(Ok(mut authorization)) = authorizations.next().await {
        let name = authorization.identifier().to_string();
        let Ok(state) = authorization.refresh().await else {
            continue;
        };
        let errors = state.challenges.iter().filter_map(|c| c.error.as_ref());
        reasons.extend(errors.map(|error| format!("{name}: {}", Error::Api(error.clone()))));
    }
    match reasons.is_empty() {
        true => "the server refused the order".into(),
        false => reasons.join("; "),
    }
}
