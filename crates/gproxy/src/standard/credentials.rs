use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aes_gcm::{Aes256Gcm, KeyInit, aead::AeadInOut};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::seal::proxy_scope;
use crate::{
    channel::{
        Failure,
        builtin::{Account, Issuer, Material, Provider, RefreshReason, RenewError, Save},
    },
    client::OutboundClient,
    store::{Error, Store},
};

const FORMAT: u8 = 1;
const NONCE: usize = 12;
const TAG: usize = 16;
const LIMIT: usize = 64 * 1024;
const SKEW_MS: u64 = 60_000;
const STRIPES: usize = 64;
const ISSUERS_FOR: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("credential not found")]
    NotFound,
    #[error("credential is invalid")]
    Invalid,
    #[error("credential encryption or authentication failed")]
    Crypto,
    #[error("credential was changed concurrently")]
    Conflict,
    #[error("credential storage failed")]
    Storage,
    #[error("credential token URL is not allowed")]
    Url,
    #[error("credential cannot be refreshed")]
    Unrefreshable,
    #[error("credential refresh failed")]
    Refresh,
    #[error("credential was rejected by the vendor")]
    Rejected,
}

impl From<Error> for CredentialError {
    fn from(error: Error) -> Self {
        match error {
            Error::Conflict => Self::Conflict,
            _ => Self::Storage,
        }
    }
}

type Result<T> = std::result::Result<T, CredentialError>;

#[derive(Serialize, Deserialize)]
struct OAuth {
    access_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
}

impl OAuth {
    fn expires_within(&self, margin_ms: u64) -> bool {
        self.expires_at_ms
            .is_some_and(|at| at <= now_ms().saturating_add(margin_ms))
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
}

enum Secret {
    Key(String),
    OAuth(OAuth),
    Vendor(Material),
}

impl Secret {
    fn parse(text: String) -> Result<Self> {
        if text.is_empty() || text.len() > LIMIT {
            return Err(CredentialError::Invalid);
        }
        if !text.starts_with('{') {
            return Ok(Self::Key(text));
        }
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| CredentialError::Invalid)?;
        if value.get("auth_kind").is_some() && value.get("secret").is_some() {
            return serde_json::from_value(value)
                .map(Self::Vendor)
                .map_err(|_| CredentialError::Invalid);
        }
        let oauth: OAuth = serde_json::from_value(value).map_err(|_| CredentialError::Invalid)?;
        if oauth.access_token.is_empty() {
            return Err(CredentialError::Invalid);
        }
        Ok(Self::OAuth(oauth))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Renewal {
    Due,
    /// The vendor refused this version.
    Refused(i64),
    Forced,
}

struct Inner {
    store: Store,
    cipher: Aes256Gcm,
    refreshes: [Mutex<()>; STRIPES],
    issuers: Mutex<Option<(Instant, Vec<Issuer>)>>,
}

#[derive(Clone)]
pub struct Credentials(Arc<Inner>);

impl Credentials {
    pub fn new(store: Store, key: [u8; 32]) -> Self {
        Self(Arc::new(Inner {
            store,
            cipher: Aes256Gcm::new(&key.into()),
            refreshes: std::array::from_fn(|_| Mutex::new(())),
            issuers: Mutex::new(None),
        }))
    }

    pub(crate) fn store(&self) -> &Store {
        &self.0.store
    }

    pub async fn verify(&self, id: &str) -> Result<()> {
        self.load(id).await.map(drop)
    }

    pub async fn put(&self, id: &str, secret: &str, expected: Option<i64>) -> Result<i64> {
        if id.is_empty() {
            return Err(CredentialError::Invalid);
        }
        Secret::parse(secret.to_owned())?;
        let sealed = self.seal(&make_scope(id), secret.as_bytes())?;
        Ok(match expected {
            Some(version) => self.0.store.update_credential(id, version, sealed).await?,
            None => {
                self.0
                    .store
                    .insert_credential(id, sealed, now_ms() as i64)
                    .await?
            }
        })
    }

    /// Held while a credential is read, renewed and stored again.
    pub(crate) async fn exclusive(&self, id: &str) -> tokio::sync::MutexGuard<'_, ()> {
        let stripe = usize::from(blake3::hash(id.as_bytes()).as_bytes()[0]) % STRIPES;
        self.0.refreshes[stripe].lock().await
    }

    pub(crate) async fn account(&self, id: &str) -> Result<Account> {
        let (secret, version) = self.load(id).await?;
        let material = match secret {
            Secret::Vendor(material) => material,
            Secret::Key(key) => Material {
                auth_kind: "api_key".into(),
                secret: serde_json::json!({"api_key":key}),
                metadata: serde_json::json!({}),
                expires_at_ms: None,
            },
            Secret::OAuth(_) => return Err(CredentialError::Invalid),
        };
        Ok(Account {
            id: id.to_owned(),
            version,
            material,
        })
    }

    pub(super) async fn vendor(&self, id: &str, provider: &Arc<Provider>) -> Result<Arc<Account>> {
        let account = self.account(id).await?;
        if provider.due(&account, now_ms() as i64).is_none() {
            return Ok(Arc::new(account));
        }
        self.renew(id, provider, Renewal::Due).await
    }

    /// Replace the version that the vendor refused. Of concurrent callers only
    /// the first one renews it.
    pub(super) async fn recover(
        &self,
        id: &str,
        provider: &Arc<Provider>,
        refused: i64,
    ) -> Result<()> {
        let renewal = Renewal::Refused(refused);
        self.renew(id, provider, renewal).await.map(drop)
    }

    pub(super) async fn refresh(&self, id: &str, provider: &Arc<Provider>) -> Result<()> {
        if !provider.renewable(&self.account(id).await?) {
            return Err(CredentialError::Unrefreshable);
        }
        self.renew(id, provider, Renewal::Forced).await.map(drop)
    }

    async fn renew(
        &self,
        id: &str,
        provider: &Arc<Provider>,
        renewal: Renewal,
    ) -> Result<Arc<Account>> {
        // A cancelled request must not lose a rotated login.
        let (this, provider, id) = (self.clone(), provider.clone(), id.to_owned());
        tokio::spawn(async move {
            let stripe = usize::from(blake3::hash(id.as_bytes()).as_bytes()[0]) % STRIPES;
            let _guard = this.0.refreshes[stripe].lock().await;
            let account = this.account(&id).await?;
            let reason = match renewal {
                Renewal::Refused(version) if version != account.version => None,
                Renewal::Refused(_) => Some(RefreshReason::UnauthorizedRecovery),
                Renewal::Forced => Some(RefreshReason::Forced),
                Renewal::Due => provider.due(&account, now_ms() as i64),
            };
            let Some(reason) = reason else {
                return Ok(Arc::new(account));
            };
            // Whoever held the lock before may have been rejected for good.
            let supply = this.0.store.supply(&[id.as_str()]).await?;
            let invalid = supply
                .credentials
                .get(&id)
                .is_some_and(|state| state.invalid.is_some());
            if invalid && renewal != Renewal::Forced {
                return Err(CredentialError::Rejected);
            }
            let error = match provider.renew(&account, reason).await {
                Ok(next) => return Ok(Arc::new(next)),
                Err(error) => error,
            };
            let current = this.account(&id).await?;
            let usable = !matches!(renewal, Renewal::Refused(_))
                && current
                    .material
                    .expires_at_ms
                    .is_some_and(|at| at > now_ms() as i64);
            if current.version != account.version || usable && renewal == Renewal::Due {
                return Ok(Arc::new(current));
            }
            let RenewError::Rejected(why) = error else {
                return Err(CredentialError::Refresh);
            };
            // The access token still works.
            if usable {
                return Err(CredentialError::Rejected);
            }
            this.0
                .store
                .invalidate_credential(&id, account.version, public_reason(&why))
                .await?;
            Err(CredentialError::Rejected)
        })
        .await
        .map_err(|_| CredentialError::Refresh)?
    }

    pub(super) async fn resolve(
        &self,
        id: &str,
        token_url: Option<&str>,
        client: &Arc<dyn OutboundClient>,
    ) -> Result<(String, bool)> {
        let oauth = match self.load(id).await?.0 {
            Secret::Vendor(_) => return Err(CredentialError::Invalid),
            Secret::Key(key) => return Ok((key, false)),
            Secret::OAuth(oauth) => oauth,
        };
        if !oauth.expires_within(SKEW_MS) {
            return Ok((oauth.access_token, true));
        }
        let refreshed = match token_url {
            Some(url) => self.refresh_due(id, url, client.clone()).await,
            None => Err(CredentialError::Unrefreshable),
        };
        match self.load(id).await?.0 {
            Secret::Vendor(_) => Err(CredentialError::Invalid),
            Secret::Key(key) => Ok((key, false)),
            Secret::OAuth(latest) if !latest.expires_within(0) => Ok((latest.access_token, true)),
            Secret::OAuth(_) => Err(refreshed.err().unwrap_or(CredentialError::Refresh)),
        }
    }

    pub async fn refresh_due(
        &self,
        id: &str,
        token_url: &str,
        client: Arc<dyn OutboundClient>,
    ) -> Result<()> {
        let this = self.clone();
        let (id, url) = (id.to_owned(), token_url.to_owned());
        // A dropped request must not lose a rotated refresh token before it is stored.
        tokio::spawn(async move { this.refresh_locked(&id, &url, client.as_ref()).await })
            .await
            .map_err(|_| CredentialError::Refresh)?
    }

    async fn refresh_locked(
        &self,
        id: &str,
        token_url: &str,
        client: &dyn OutboundClient,
    ) -> Result<()> {
        let stripe = usize::from(blake3::hash(id.as_bytes()).as_bytes()[0]) % STRIPES;
        let _guard = self.0.refreshes[stripe].lock().await;
        let (secret, version) = self.load(id).await?;
        let Secret::OAuth(mut oauth) = secret else {
            return Ok(());
        };
        if !oauth.expires_within(SKEW_MS) {
            return Ok(());
        }
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            request_token(token_url, &oauth, client),
        )
        .await
        .map_err(|_| CredentialError::Refresh)??;
        let lifetime = response.expires_in.unwrap_or(3600);
        if response.access_token.is_empty() || lifetime == 0 {
            return Err(CredentialError::Refresh);
        }
        oauth.access_token = response.access_token;
        oauth.expires_at_ms = Some(now_ms().saturating_add(lifetime.saturating_mul(1000)));
        if let Some(rt) = response.refresh_token.filter(|rt| !rt.is_empty()) {
            oauth.refresh_token = Some(rt);
        }
        let text = serde_json::to_string(&oauth).map_err(|_| CredentialError::Invalid)?;
        let sealed = self.seal(&make_scope(id), text.as_bytes())?;
        self.0.store.update_credential(id, version, sealed).await?;
        Ok(())
    }

    pub(super) fn seal(&self, scope: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE];
        getrandom::fill(&mut nonce).map_err(|_| CredentialError::Crypto)?;
        let mut out = Vec::with_capacity(NONCE + 1 + plain.len() + TAG);
        out.extend_from_slice(&nonce);
        out.push(FORMAT);
        out.extend_from_slice(plain);
        let data = (&mut out[NONCE..]).into();
        let tag = self
            .0
            .cipher
            .encrypt_inout_detached(&nonce.into(), scope, data)
            .map_err(|_| CredentialError::Crypto)?;
        out.extend_from_slice(&tag);
        Ok(out)
    }

    pub(super) fn open_bytes(&self, scope: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
        let (nonce, rest) = sealed
            .split_first_chunk::<NONCE>()
            .ok_or(CredentialError::Crypto)?;
        let (body, tag) = rest
            .split_last_chunk::<TAG>()
            .ok_or(CredentialError::Crypto)?;
        let mut plain = body.to_vec();
        self.0
            .cipher
            .decrypt_inout_detached(nonce.into(), scope, plain.as_mut_slice().into(), tag.into())
            .map_err(|_| CredentialError::Crypto)?;
        if plain.first().copied() != Some(FORMAT) {
            return Err(CredentialError::Crypto);
        }
        Ok(plain[1..].to_vec())
    }

    async fn load(&self, id: &str) -> Result<(Secret, i64)> {
        let (text, version) = self.text(id).await?;
        Ok((Secret::parse(text)?, version))
    }

    /// What `put` accepts again. An API key without settings of its vendor is
    /// returned alone.
    pub async fn secret(&self, id: &str) -> Result<String> {
        let (secret, _) = self.load(id).await?;
        let material = match secret {
            Secret::Key(key) => return Ok(key),
            Secret::OAuth(oauth) => {
                return serde_json::to_string_pretty(&oauth).map_err(|_| CredentialError::Invalid);
            }
            Secret::Vendor(material) => material,
        };
        if material.auth_kind == "api_key"
            && let Some(fields) = material.secret.as_object()
            && fields.len() == 1
            && let Some(key) = fields.get("api_key").and_then(|key| key.as_str())
        {
            return Ok(key.to_owned());
        }
        serde_json::to_string_pretty(&material).map_err(|_| CredentialError::Invalid)
    }

    /// None if it is not stored or belongs to no vendor.
    pub async fn material(&self, id: &str) -> Result<Option<Material>> {
        match self.load(id).await {
            Ok((Secret::Vendor(material), _)) => Ok(Some(material)),
            Ok(_) | Err(CredentialError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Answers unauthenticated requests, so the credentials are read at most
    /// every few seconds.
    pub async fn issuer(&self, id: &str) -> Result<Option<Issuer>> {
        let mut issuers = self.0.issuers.lock().await;
        let fresh = issuers
            .as_ref()
            .is_some_and(|(read, _)| read.elapsed() < ISSUERS_FOR);
        if !fresh {
            let stored = self.0.store.credentials().await?;
            let found = stored.iter().filter_map(|stored| {
                let sealed = self.open_bytes(&make_scope(&stored.id), &stored.ciphertext);
                let text = String::from_utf8(sealed.ok()?).ok()?;
                match Secret::parse(text).ok()? {
                    Secret::Vendor(material) => material.issuer(),
                    _ => None,
                }
            });
            *issuers = Some((Instant::now(), found.collect()));
        }
        let known = issuers.iter().flat_map(|(_, issuers)| issuers);
        Ok(known
            .into_iter()
            .find(|issuer| issuer.id() == Some(id))
            .cloned())
    }

    /// The stored text, which `put` accepts again.
    pub(super) async fn text(&self, id: &str) -> Result<(String, i64)> {
        let cred = self
            .0
            .store
            .credential(id)
            .await
            .map_err(|_| CredentialError::Storage)?
            .ok_or(CredentialError::NotFound)?;
        let sealed = &cred.ciphertext;
        let plain = self.open_bytes(&make_scope(id), sealed)?;
        let text = String::from_utf8(plain).map_err(|_| CredentialError::Invalid)?;
        Ok((text, cred.version))
    }
}

/// Operators see the reason. Keep codes, not text the vendor may have quoted.
fn public_reason(why: &str) -> &str {
    let code = (1..=64).contains(&why.len())
        && why
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.'));
    if code { why } else { "refresh rejected" }
}

pub(super) fn make_scope(id: &str) -> Vec<u8> {
    let mut s = Vec::with_capacity(1 + 4 + id.len());
    s.push(FORMAT);
    s.extend_from_slice(&(id.len() as u32).to_le_bytes());
    s.extend_from_slice(id.as_bytes());
    s
}

/// A draft may still refer to newer settings that nothing published uses.
pub(super) fn abandoned_before() -> i64 {
    now_ms() as i64 - 7 * 86_400_000
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

async fn request_token(
    token_url: &str,
    oauth: &OAuth,
    client: &dyn OutboundClient,
) -> Result<TokenResponse> {
    super::trusted(token_url).map_err(|_| CredentialError::Url)?;
    let rt = oauth.refresh_token.as_deref().unwrap_or("");
    if rt.is_empty() {
        return Err(CredentialError::Unrefreshable);
    }
    let body = {
        let mut enc = form_urlencoded::Serializer::new(String::new());
        enc.append_pair("grant_type", "refresh_token");
        enc.append_pair("refresh_token", rt);
        if let Some(cid) = &oauth.client_id {
            enc.append_pair("client_id", cid);
        }
        if let Some(cs) = &oauth.client_secret {
            enc.append_pair("client_secret", cs);
        }
        enc.finish()
    };
    use crate::transport::{Body, Request};
    use futures_util::TryStreamExt;
    let url = url::Url::parse(token_url).map_err(|_| CredentialError::Url)?;
    let request = Request {
        method: http::Method::POST,
        path: url.path().to_owned(),
        query: None,
        headers: http::HeaderMap::from_iter([(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/x-www-form-urlencoded"),
        )]),
        body: Body::Complete(body.into()),
    };
    let resp = client
        .send(&url[..url::Position::BeforePath], request)
        .await
        .map_err(|_| CredentialError::Refresh)?;
    if !resp.status.is_success() {
        return Err(CredentialError::Refresh);
    }
    let mut buf = Vec::new();
    let mut append = |chunk: &[u8]| {
        if chunk.len() > LIMIT - buf.len() {
            return Err(CredentialError::Refresh);
        }
        buf.extend_from_slice(chunk);
        Ok(())
    };
    match resp.body {
        Body::Complete(bytes) => append(&bytes)?,
        Body::Stream(mut stream) => {
            while let Some(chunk) = stream
                .try_next()
                .await
                .map_err(|_| CredentialError::Refresh)?
            {
                append(&chunk)?;
            }
        }
    }
    serde_json::from_slice::<TokenResponse>(&buf).map_err(|_| CredentialError::Refresh)
}

impl Save for Credentials {
    fn replace<'a>(
        &'a self,
        account: &'a Account,
        next: &'a Material,
    ) -> futures_util::future::BoxFuture<'a, std::result::Result<i64, Failure>> {
        Box::pin(async move { self.save(account, next).await.map_err(|_| unsaved()) })
    }

    fn rotate<'a>(
        &'a self,
        account: &'a Account,
        next: &'a Material,
    ) -> futures_util::future::BoxFuture<'a, std::result::Result<(), Failure>> {
        Box::pin(async move {
            match self.save(account, next).await {
                Ok(_) | Err(CredentialError::Conflict) => Ok(()),
                Err(_) => Err(unsaved()),
            }
        })
    }
}

fn unsaved() -> Failure {
    Failure::Transport("cannot persist rotated credential".into())
}

impl Credentials {
    pub(crate) async fn save(&self, account: &Account, next: &Material) -> Result<i64> {
        let text = serde_json::to_string(next).map_err(|_| CredentialError::Invalid)?;
        self.put(&account.id, &text, Some(account.version)).await
    }

    pub async fn save_proxy(
        &self,
        url: &str,
    ) -> std::result::Result<crate::config::ProxyRef, crate::management::ManagementError> {
        use crate::{
            config::{ProxyRef, proxy_address, proxy_url},
            management::ManagementError as Error,
        };
        let url = proxy_url(url);
        let address = proxy_address(&url)?;
        // A random JS-safe immutable ID also binds ciphertext to this revision.
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
        let revision = i64::from_le_bytes(bytes) & ((1 << 53) - 1);
        let ciphertext = self
            .seal(proxy_scope(revision).as_bytes(), url.as_bytes())
            .map_err(|_| Error::Unavailable)?;
        self.store()
            .insert_proxy(revision, ciphertext, now_ms() as i64)
            .await?;
        Ok(ProxyRef { revision, address })
    }

    /// Erases what the new document no longer names, and what was stored long
    /// ago but never saved in a document.
    pub(super) async fn discard_removed(
        &self,
        previous: Option<&crate::config::Document>,
        document: &crate::config::Document,
    ) -> std::result::Result<(), crate::management::ManagementError> {
        let used: std::collections::HashSet<_> = document.credentials().collect();
        let mut unused = self.store().credentials_before(abandoned_before()).await?;
        let removed = previous.into_iter().flat_map(|old| old.credentials());
        unused.extend(removed.map(str::to_owned));
        for id in unused {
            if !used.contains(id.as_str()) {
                self.store().delete_credential(&id).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn discard_proxies(
        &self,
        previous: Option<&crate::config::Document>,
        document: &crate::config::Document,
    ) -> std::result::Result<(), crate::management::ManagementError> {
        let mut unused = match previous {
            Some(previous) => previous.network.proxies(),
            None => self.store().proxies_before(abandoned_before()).await?,
        };
        let used = document.network.proxies();
        unused.retain(|revision| !used.contains(revision));
        if !unused.is_empty() {
            self.store().delete_proxies(&unused).await?;
        }
        Ok(())
    }

    pub(crate) async fn proxy_url(
        &self,
        reference: &crate::config::ProxyRef,
    ) -> std::result::Result<String, crate::management::ManagementError> {
        use crate::{config::proxy_address, management::ManagementError as Error};
        let invalid = || Error::InvalidField {
            field: "network.proxy".into(),
            reason: "unknown proxy revision or address".into(),
        };
        let ciphertext = self
            .store()
            .proxy_revision(reference.revision)
            .await?
            .ok_or_else(invalid)?;
        let plain = self
            .open_bytes(proxy_scope(reference.revision).as_bytes(), &ciphertext)
            .map_err(|_| Error::Unavailable)?;
        let url = String::from_utf8(plain).map_err(|_| Error::Unavailable)?;
        if proxy_address(&url)? != reference.address {
            return Err(invalid());
        }
        Ok(url)
    }
}
