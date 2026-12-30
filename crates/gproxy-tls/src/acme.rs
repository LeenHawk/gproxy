//! Requests and renews the certificate.
use crate::{
    Result, Settings, context,
    dns::Records,
    listener::{Certificate, Challenges},
};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, CertificateIdentifier, ChallengeType, Error,
    Identifier, NewAccount, NewOrder, Order, OrderStatus, RetryPolicy,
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
use tokio::{net::TcpListener, time};
use x509_parser::pem::Pem;

/// Let's Encrypt allows five failed validations per name and hour.
const FIRST_RETRY: Duration = Duration::from_secs(15 * 60);
const LAST_RETRY: Duration = Duration::from_secs(6 * 3600);
const CHECK: Duration = Duration::from_secs(6 * 3600);
const ISSUE: Duration = Duration::from_secs(10 * 60);

/// Creates a new owner-only file.
fn create(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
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
        let mut file = create(&draft)?;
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

pub struct Acme {
    settings: Settings,
    path: PathBuf,
    stored: Stored,
    certificate: Certificate,
    challenges: Challenges,
    listener: Option<TcpListener>,
    /// Where plain HTTP is redirected to.
    port: u16,
}

impl Acme {
    /// `data_dir` has to exist.
    pub async fn open(
        settings: Settings,
        data_dir: &Path,
        host: IpAddr,
        port: u16,
        certificate: Certificate,
    ) -> Result<Self> {
        let path = data_dir.join("tls.json");
        let stored = Stored::read(&path, settings.directory())?;
        if let Some(issued) = &stored.issued {
            certificate
                .replace(&issued.chain, &issued.key)
                .map_err(context("load the stored certificate"))?;
        }
        let listener = match settings.uses_http() {
            true => {
                let address = SocketAddr::new(host, settings.http_port);
                let bound = TcpListener::bind(address).await;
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
            result = plain => Ok(result.map_err(context("serve HTTP for tls"))?),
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
        let mut records = Records::new(&self.settings)?;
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

    async fn validate(&self, order: &mut Order, records: &mut Records) -> Result<()> {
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
