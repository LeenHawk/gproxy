//! Embedded OAuth authorization server. The host handles user sign-in, consent
//! UI, HTTP routes, retrieval of external keys and authorization of protected APIs.
//! Supply trusted Unix timestamps in milliseconds to time-dependent operations.
#![doc = include_str!("../README.md")]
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
mod wire;
mod workload;

pub use client::RegistrationPolicy;
pub use error::{AuthorizeError, ConfigError, IssuerError, IssuerErrorCode};
pub use exchange::{ACCESS_TOKEN_TYPE, JWT_TOKEN_TYPE};
pub use helpers::normalize_user_code;
pub use jsonwebtoken::{
    Algorithm, EncodingKey,
    jwk::{Jwk, JwkSet},
};
pub use memory::MemoryStore;
pub use oidc::{Login, OidcSigner};
pub use store::{Client, Grant, SecretMethod, Store, TrustedIssuer, Workload};
pub use wire::*;

use helpers::{
    challenge, digest, narrow_resources, parse_scopes, registered_redirect, secret, strings,
};
use store::{Entry, Kind};
use url::Url;

pub type Result<T, E = IssuerError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Copy)]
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

#[derive(Debug)]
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
    pub fn new(base: &str, verification_uri: &str, store: S) -> Result<Self, ConfigError> {
        for (name, value) in [("issuer", base), ("verification", verification_uri)] {
            let url = Url::parse(value).map_err(|_| ConfigError::InvalidUrl(name))?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.has_host()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
                || url.query().is_some()
                || value.contains(char::is_whitespace)
                || value.contains('\\')
            {
                return Err(ConfigError::InvalidUrl(name));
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

    pub fn with_lifetimes(mut self, ttl: Lifetimes) -> Result<Self, ConfigError> {
        if [
            ttl.code_secs,
            ttl.device_secs,
            ttl.access_secs,
            ttl.refresh_secs,
        ]
        .contains(&0)
        {
            return Err(ConfigError::ZeroLifetime);
        }
        self.lifetimes = ttl;
        Ok(self)
    }

    /// Advertise dynamic registration once the host serves its endpoint.
    #[must_use]
    pub fn with_registration_endpoint(mut self) -> Self {
        self.registration = true;
        self
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn metadata(&self) -> AuthorizationServerMetadata {
        let base = &self.base;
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
            token_endpoint_auth_methods_supported: strings(&client::AUTH_METHODS),
            revocation_endpoint_auth_methods_supported: strings(&client::AUTH_METHODS),
            introspection_endpoint_auth_methods_supported: strings(&client::SECRET_METHODS),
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

    fn requested_scopes(&self, client: &Client, scope: &str) -> Result<Vec<String>> {
        let scopes = parse_scopes(scope)?;
        client.check_scopes(&scopes)?;
        if self.oidc.is_none() && scopes.iter().any(|s| s == oidc::OPENID) {
            return Err(IssuerError::invalid_scope("OpenID Connect is disabled"));
        }
        Ok(scopes)
    }

    /// The user identity comes from an authenticated host session.
    pub async fn authorize_details(
        &self,
        user: &str,
        q: &AuthorizeQuery,
    ) -> Result<AuthorizeDetails, AuthorizeError> {
        // Nothing may be sent to the redirect URI before it is verified.
        let client = self.client(&q.client_id).await?;
        registered_redirect(&client.redirect_uris, &q.redirect_uri)?;
        self.verified_details(user, q, client).await.map_err(|e| {
            if e.code == IssuerErrorCode::ServerError {
                AuthorizeError::Page(e)
            } else {
                AuthorizeError::Redirect(AuthorizationDenied::new(q, e.code, e.description))
            }
        })
    }

    async fn verified_details(
        &self,
        user: &str,
        q: &AuthorizeQuery,
        client: Client,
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
        client.check_grant(GrantType::AuthorizationCode)?;
        let scopes = self.requested_scopes(&client, &q.scope)?;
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
    /// Errors that belong to the client are returned as `Denied`; show any `Err`
    /// on a page instead of redirecting.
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
        let details = match self.authorize_details(user, q).await {
            Ok(details) => details,
            Err(AuthorizeError::Redirect(denied)) => return Ok(AuthorizeOutcome::Denied(denied)),
            Err(AuthorizeError::Page(error)) => return Err(error),
        };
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
            return Ok(AuthorizeOutcome::Denied(AuthorizationDenied::new(
                q,
                IssuerErrorCode::AccessDenied,
                "the account holder refused the authorization",
            )));
        }
        if let Some(age) = max_age
            && !login.is_some_and(|l| l.satisfies(age, now_ms))
        {
            return Ok(AuthorizeOutcome::Denied(AuthorizationDenied::new(
                q,
                IssuerErrorCode::LoginRequired,
                "fresh authentication required",
            )));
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
