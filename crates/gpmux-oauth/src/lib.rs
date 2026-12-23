//! Embedded OAuth authorization server. The host handles user sign-in, consent
//! UI, HTTP routes, retrieval of external keys and authorization of protected APIs.
//! Supply trusted Unix timestamps in milliseconds to time-dependent operations.
#![forbid(unsafe_code)]

mod client;
mod device;
mod error;
mod exchange;
mod helpers;
mod memory;
mod oidc;
pub mod store;
mod token;
pub mod wire;
mod workload;

pub use client::RegistrationPolicy;
pub use error::{IssuerError, IssuerErrorCode};
pub use exchange::{ACCESS_TOKEN_TYPE, JWT_TOKEN_TYPE};
pub use jsonwebtoken::{
    Algorithm, EncodingKey,
    jwk::{Jwk, JwkSet},
};
pub use memory::MemoryStore;
pub use oidc::{Login, OidcSigner};
pub use store::{Client, Grant, SecretMethod, Store, TrustedIssuer, Workload};
pub use wire::*;

use helpers::*;
use store::{Entry, Kind};
use url::Url;

pub type Result<T> = std::result::Result<T, IssuerError>;

#[derive(Clone, Copy)]
pub struct Lifetimes {
    pub code_secs: u32,
    pub device_secs: u32,
    pub access_secs: u32,
    pub refresh_secs: u32,
}

impl Default for Lifetimes {
    fn default() -> Self {
        Self {
            code_secs: 300,
            device_secs: 900,
            access_secs: 3600,
            refresh_secs: 2_592_000,
        }
    }
}

pub struct Issuer<S> {
    base: String,
    verification_uri: String,
    lifetimes: Lifetimes,
    registration: bool,
    oidc: Option<OidcSigner>,
    store: S,
}

impl<S: Store> Issuer<S> {
    /// Both URLs come from trusted configuration. A base can include a mount such as /v1.
    pub fn new(base: &str, verification_uri: &str, store: S) -> Result<Self> {
        for value in [base, verification_uri] {
            let url = Url::parse(value)
                .map_err(|_| IssuerError::invalid_request("invalid issuer or verification URL"))?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.has_host()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
                || url.query().is_some()
                || value.contains(char::is_whitespace)
                || value.contains('\\')
            {
                return Err(IssuerError::invalid_request(
                    "expected an HTTP(S) URL without credentials, query or fragment",
                ));
            }
        }
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            verification_uri: verification_uri.to_owned(),
            lifetimes: Lifetimes::default(),
            registration: false,
            oidc: None,
            store,
        })
    }

    pub fn with_lifetimes(mut self, ttl: Lifetimes) -> Result<Self> {
        if [
            ttl.code_secs,
            ttl.device_secs,
            ttl.access_secs,
            ttl.refresh_secs,
        ]
        .contains(&0)
        {
            return Err(IssuerError::invalid_request("lifetimes must be positive"));
        }
        self.lifetimes = ttl;
        Ok(self)
    }

    /// Advertise dynamic registration once the host serves its endpoint.
    pub fn with_registration_endpoint(mut self) -> Self {
        self.registration = true;
        self
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn metadata(&self) -> AuthorizationServerMetadata {
        let base = &self.base;
        let methods = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        AuthorizationServerMetadata {
            issuer: base.clone(),
            authorization_endpoint: format!("{base}/oauth/authorize"),
            token_endpoint: format!("{base}/oauth/token"),
            device_authorization_endpoint: format!("{base}/oauth/device/code"),
            revocation_endpoint: format!("{base}/oauth/revoke"),
            introspection_endpoint: format!("{base}/oauth/introspect"),
            registration_endpoint: self.registration.then(|| format!("{base}/oauth/register")),
            response_types_supported: vec!["code".into()],
            grant_types_supported: vec![
                GrantType::AuthorizationCode,
                GrantType::RefreshToken,
                GrantType::ClientCredentials,
                GrantType::DeviceCode,
                GrantType::JwtBearer,
                GrantType::TokenExchange,
            ],
            code_challenge_methods_supported: vec!["S256".into()],
            token_endpoint_auth_methods_supported: methods(&client::AUTH_METHODS),
            revocation_endpoint_auth_methods_supported: methods(&client::AUTH_METHODS),
            introspection_endpoint_auth_methods_supported: methods(&client::SECRET_METHODS),
        }
    }

    async fn client(&self, id: &str) -> Result<Client> {
        if id.is_empty() {
            return Err(IssuerError::invalid_request("client_id is required"));
        }
        self.store
            .client(id)
            .await?
            .ok_or_else(|| IssuerError::invalid_client("unknown or disabled client"))
    }

    async fn allow(
        &self,
        user: Option<&str>,
        client: &str,
        scopes: &[String],
        resources: &[String],
    ) -> Result<()> {
        if !self.store.allowed(user, client, scopes, resources).await? {
            return Err(IssuerError::unauthorized_client(
                "client, scopes or resources not allowed for this account",
            ));
        }
        Ok(())
    }

    /// The user identity comes from an authenticated host session.
    pub async fn authorize_details(
        &self,
        user: &str,
        q: &AuthorizeQuery,
    ) -> Result<AuthorizeDetails> {
        if q.response_type != "code" {
            return Err(IssuerError::unsupported_response_type(
                "response_type must be code",
            ));
        }
        if !q.code_challenge_method.eq_ignore_ascii_case("S256") {
            return Err(IssuerError::invalid_request("S256 PKCE is required"));
        }
        challenge(&q.code_challenge)?;
        let client = self.client(&q.client_id).await?;
        client.check_grant(GrantType::AuthorizationCode)?;
        registered_redirect(&client.redirect_uris, &q.redirect_uri)?;
        let scopes = parse_scopes(&q.scope)?;
        client.check_scopes(&scopes)?;
        if scopes.iter().any(|s| s == oidc::OPENID) && self.oidc.is_none() {
            return Err(IssuerError::invalid_scope("OpenID Connect is disabled"));
        }
        let max_age = if self.openid(&scopes).is_some() {
            q.max_age
                .as_deref()
                .map(|age| {
                    age.parse::<u64>().map_err(|_| {
                        IssuerError::invalid_request("max_age must be a nonnegative integer")
                    })
                })
                .transpose()?
        } else {
            None
        };
        let resources = narrow_resources(&q.resource, &client.resources)?;
        self.allow(Some(user), &client.id, &scopes, &resources)
            .await?;
        Ok(AuthorizeDetails {
            max_age,
            client_id: client.id,
            client_name: client.name,
            scopes,
            resources,
            redirect_uri: q.redirect_uri.clone(),
            state: q.state.clone(),
            user_id: user.to_owned(),
        })
    }

    /// Pass the same request that the host bound to this user's consent screen.
    pub async fn authorize(
        &self,
        user: &str,
        q: &AuthorizeQuery,
        decision: ConsentDecision,
        now_ms: i64,
    ) -> Result<AuthorizeOutcome> {
        self.authorize_session(user, q, decision, None, now_ms)
            .await
    }

    /// Supply the authenticated session when honoring an OIDC max_age request.
    pub async fn authorize_session(
        &self,
        user: &str,
        q: &AuthorizeQuery,
        decision: ConsentDecision,
        login: Option<Login>,
        now_ms: i64,
    ) -> Result<AuthorizeOutcome> {
        let details = self.authorize_details(user, q).await?;
        let AuthorizeDetails {
            max_age,
            client_id,
            user_id,
            redirect_uri,
            scopes,
            resources,
            state,
            ..
        } = details;
        if decision == ConsentDecision::Deny {
            return Ok(AuthorizeOutcome::Denied(AuthorizationDenied {
                redirect_uri,
                state,
                error: "access_denied".into(),
                error_description: "the account holder refused the authorization".into(),
            }));
        }
        if let Some(age) = max_age
            && !login.is_some_and(|l| l.satisfies(age, now_ms))
        {
            return Ok(AuthorizeOutcome::Denied(AuthorizationDenied {
                redirect_uri,
                state,
                error: "login_required".into(),
                error_description: "fresh authentication required".into(),
            }));
        }
        let grant = Grant {
            auth_time: self
                .openid(&scopes)
                .and(login)
                .map(|l| l.authenticated_at_ms / 1000),
            id: secret()?,
            client_id,
            user_id: Some(user_id),
            nonce: self.openid(&scopes).and_then(|_| q.nonce.clone()),
            scopes,
            resources,
            actor: None,
        };
        let code = secret()?;
        let kind = Kind::Code {
            grant,
            redirect_uri: redirect_uri.clone(),
            challenge: q.code_challenge.clone(),
        };
        self.store
            .insert(Entry::new(&code, kind, now_ms, self.lifetimes.code_secs))
            .await?;
        Ok(AuthorizeOutcome::Issued(AuthorizationIssued {
            code,
            redirect_uri,
            state,
        }))
    }
}

impl Entry {
    fn new(plaintext: &str, kind: Kind, now_ms: i64, ttl: u32) -> Self {
        Self {
            digest: digest(plaintext),
            expires_at_ms: now_ms.saturating_add(i64::from(ttl) * 1000),
            kind,
            consumed: false,
        }
    }
}
