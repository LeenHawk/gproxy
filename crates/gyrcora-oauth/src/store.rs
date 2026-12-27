//! Persistence boundary. Each store belongs to a single issuer.
//! Only digests cross this boundary for bearer credentials and exchange secrets.
use crate::{GrantType, IssuerError, Result};
use jsonwebtoken::jwk::JwkSet;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::future::Future;

pub type Digest = [u8; 32];

/// The host can bind its own permission and quota records to the stable grant ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    /// None when the client acts on its own behalf.
    pub user_id: Option<String>,
    pub client_id: String,
    pub scopes: Vec<String>,
    /// Empty when the grant is not bound to any resource.
    pub resources: Vec<String>,
    /// OpenID Connect nonce, only present until the code is redeemed.
    #[serde(default)]
    pub nonce: Option<String>,
    /// Unix seconds of the original interactive sign-in, retained across refreshes.
    #[serde(default)]
    pub auth_time: Option<i64>,
    /// The other client that obtained this token by token exchange.
    #[serde(default)]
    pub actor: Option<String>,
}

/// Confidential client authentication always uses the registered transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretMethod {
    ClientSecretBasic,
    ClientSecretPost,
}

impl SecretMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClientSecretBasic => "client_secret_basic",
            Self::ClientSecretPost => "client_secret_post",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientSecret {
    pub method: SecretMethod,
    pub digest: Digest,
}

/// A registered, enabled client. Defaults permit nothing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Client {
    pub id: String,
    pub name: String,
    /// SHA-256 of a random secret, see [`Client::issue_secret`]. None for a
    /// public client.
    pub secret: Option<ClientSecret>,
    pub redirect_uris: Vec<String>,
    pub grant_types: Vec<GrantType>,
    pub scopes: Vec<String>,
    /// Resource URIs this client may request tokens for.
    pub resources: Vec<String>,
    /// Allows introspection of tokens for these resources. An empty list
    /// covers tokens that are not bound to a resource.
    pub introspection: Option<Vec<String>>,
}

impl Client {
    /// Run at registration, before exposing the client to the issuer.
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(IssuerError::invalid_client_metadata("missing client id"));
        }
        if self.secret.is_none()
            && (self.introspection.is_some()
                || self.grant_types.contains(&GrantType::ClientCredentials)
                || self.grant_types.contains(&GrantType::TokenExchange))
        {
            return Err(IssuerError::invalid_client_metadata(
                "client credentials, token exchange and introspection require a secret",
            ));
        }
        for resource in &self.resources {
            if resource.contains('#') || url::Url::parse(resource).is_err() {
                return Err(IssuerError::invalid_client_metadata(
                    "expected an absolute resource URI without a fragment",
                ));
            }
        }
        for uri in &self.redirect_uris {
            if uri.contains(['*', '#', '\\'])
                || uri.contains(char::is_whitespace)
                || !uri.contains("://")
                || url::Url::parse(uri).is_err()
            {
                return Err(IssuerError::invalid_redirect_uri(
                    "expected an exact absolute redirect URI without a fragment",
                ));
            }
        }
        Ok(())
    }

    /// Replace the secret and return its plaintext, which is not kept.
    pub fn issue_secret(&mut self) -> Result<String> {
        self.issue_secret_with(SecretMethod::ClientSecretBasic)
    }

    pub fn issue_secret_with(&mut self, method: SecretMethod) -> Result<String> {
        let secret = crate::helpers::secret()?;
        self.secret = Some(ClientSecret {
            method,
            digest: crate::helpers::digest(&secret),
        });
        Ok(secret)
    }

    pub(crate) fn check_grant(&self, grant_type: GrantType) -> Result<()> {
        if !self.grant_types.contains(&grant_type) {
            return Err(IssuerError::unauthorized_client(
                "grant type is not registered for this client",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_scopes(&self, scopes: &[String]) -> Result<()> {
        if scopes.iter().any(|scope| !self.scopes.contains(scope)) {
            return Err(IssuerError::invalid_scope(
                "scope is not registered for this client",
            ));
        }
        Ok(())
    }
}

/// An external identity provider whose assertions are accepted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedIssuer {
    /// Exact `iss` value.
    pub issuer: String,
    /// Current verification keys, fetched and refreshed by the host.
    pub jwks: JwkSet,
    /// The first matching entry selects the local identity.
    pub workloads: Vec<Workload>,
}

/// Maps an external subject to a local account and the most it may obtain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workload {
    /// Exact `sub` value.
    pub subject: String,
    /// Further claims that must be present with equal values.
    #[serde(default)]
    pub claims: Map<String, Value>,
    pub user_id: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub resources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Pending,
    Approved(Grant),
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub user_code: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub resources: Vec<String>,
    pub decision: Decision,
    pub polling: Polling,
}

pub const DEVICE_INTERVAL_SECS: i64 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Polling {
    pub next_ms: i64,
    pub interval_secs: i64,
}

impl Polling {
    pub fn new(now_ms: i64) -> Self {
        Self {
            next_ms: now_ms,
            interval_secs: DEVICE_INTERVAL_SECS,
        }
    }

    /// RFC 8628 §3.5. A too-early poll increases every subsequent interval.
    /// Persist the updated schedule even when the reply is slow_down.
    pub fn advance(&mut self, now_ms: i64) -> Result<()> {
        let early = now_ms < self.next_ms;
        if early {
            self.interval_secs = self.interval_secs.saturating_add(5);
        }
        self.next_ms = now_ms.saturating_add(self.interval_secs.saturating_mul(1000));
        if early {
            return Err(IssuerError::slow_down(
                "increase the polling interval by five seconds",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Code {
        grant: Grant,
        redirect_uri: String,
        challenge: String,
    },
    Device(Device),
    Access(Grant),
    Refresh(Grant),
}

impl Kind {
    pub fn grant(&self) -> Option<&Grant> {
        match self {
            Self::Code { grant, .. } | Self::Access(grant) | Self::Refresh(grant) => Some(grant),
            Self::Device(Device {
                decision: Decision::Approved(grant),
                ..
            }) => Some(grant),
            Self::Device(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub digest: Digest,
    pub expires_at_ms: i64,
    pub kind: Kind,
    pub consumed: bool,
}

/// A usable access token.
#[derive(Debug)]
pub struct Access {
    pub grant: Grant,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Copy)]
pub enum Lookup<'a> {
    Digest(Digest),
    UserCode(&'a str),
}

/// A store error must only expose a client-safe description. Map internal
/// errors to [`IssuerError::server_error`] and attach them with
/// [`IssuerError::with_source`] for the host to log.
pub trait Store: Send + Sync {
    /// Only return enabled clients validated at registration.
    fn client(&self, id: &str) -> impl Future<Output = Result<Option<Client>>> + Send;
    /// Add a validated client without replacing an existing one.
    fn register(&self, client: Client) -> impl Future<Output = Result<()>> + Send;
    /// Look up an enabled external issuer by its exact `iss` value.
    fn trusted_issuer(
        &self,
        issuer: &str,
    ) -> impl Future<Output = Result<Option<TrustedIssuer>>> + Send;
    /// Check current subject, client, scope and resource policy, including
    /// account status. There is no user when a client acts on its own behalf.
    fn allowed(
        &self,
        user_id: Option<&str>,
        client_id: &str,
        scopes: &[String],
        resources: &[String],
    ) -> impl Future<Output = Result<bool>> + Send;
    /// Resolve an unexpired access token and its current grant, user and
    /// client permissions in one consistent read. Reject all other kinds.
    fn resolve_access(
        &self,
        digest: Digest,
        now_ms: i64,
    ) -> impl Future<Output = Result<Option<Access>>> + Send;

    /// Insert without replacing an existing digest or active user code.
    fn insert(&self, entry: Entry) -> impl Future<Output = Result<()>> + Send;
    /// Hide revoked grants. Keep spent codes and refresh tokens for replay detection.
    fn find(&self, lookup: Lookup<'_>) -> impl Future<Output = Result<Option<Entry>>> + Send;
    /// Atomically check the requesting client and advance device.polling on
    /// live polls. Commit the counter even on slow_down. Never advance a
    /// different client's schedule, or a denied, consumed or expired one.
    fn poll_device(
        &self,
        digest: Digest,
        client_id: &str,
        now_ms: i64,
    ) -> impl Future<Output = Result<Option<Entry>>> + Send;
    /// Decide only the same unexpired, pending device request, atomically.
    fn decide(
        &self,
        device: Digest,
        decision: Decision,
        now_ms: i64,
    ) -> impl Future<Output = Result<bool>> + Send;
    /// In one transaction, verify that the source is live and unchanged,
    /// consume it and insert the new tokens. On concurrent reuse, revoke the
    /// family for code/refresh sources, never for a repeated device poll.
    /// Return false on a rejected exchange, including a committed revocation.
    fn exchange(
        &self,
        source: &Entry,
        access: Entry,
        refresh: Option<Entry>,
        now_ms: i64,
    ) -> impl Future<Output = Result<bool>> + Send;
    /// Insert a derived token only if the source access token remains live in
    /// the same grant. Do the check and insert in a single transaction.
    fn derive_access(
        &self,
        source: Digest,
        access: Entry,
        now_ms: i64,
    ) -> impl Future<Output = Result<bool>> + Send;
    /// In one transaction, record a used assertion and insert its access
    /// token. Return false if the assertion was recorded before. Keep the
    /// record until `expires_at_ms`.
    fn redeem_assertion(
        &self,
        assertion: Digest,
        expires_at_ms: i64,
        access: Entry,
    ) -> impl Future<Output = Result<bool>> + Send;
    /// Make all credentials for this grant immediately unusable.
    fn revoke(&self, grant_id: &str) -> impl Future<Output = Result<()>> + Send;
}
