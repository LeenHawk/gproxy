//! OpenID Connect Core and Discovery for the grants of this issuer.
use crate::{
    ConfigError, Grant, Issuer, IssuerError, OpenIdConfiguration, Result, Store, UserInfo,
    helpers::{digest, strings},
};
use jsonwebtoken::{
    Algorithm, EncodingKey, Header, encode,
    jwk::{AlgorithmParameters, Jwk, JwkSet, PublicKeyUse, ThumbprintHash},
};
use serde::Serialize;

pub(crate) const OPENID: &str = "openid";

/// Trusted host session. A zero max_age requires a fresh login for this request.
#[derive(Debug, Clone, Copy)]
pub struct Login {
    pub authenticated_at_ms: i64,
    pub reauthenticated: bool,
}

impl Login {
    pub(crate) fn satisfies(self, max_age: u64, now_ms: i64) -> bool {
        self.authenticated_at_ms <= now_ms
            && if max_age == 0 {
                self.reauthenticated
            } else {
                now_ms.abs_diff(self.authenticated_at_ms) <= max_age.saturating_mul(1000)
            }
    }
}

/// Signs ID tokens and holds the public keys to publish.
#[derive(Debug)]
pub struct OidcSigner {
    header: Header,
    key: EncodingKey,
    jwks: JwkSet,
}

#[derive(Serialize)]
struct IdClaims<'a> {
    iss: &'a str,
    sub: &'a str,
    aud: &'a str,
    iat: i64,
    exp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_time: Option<i64>,
}

impl OidcSigner {
    /// The key must be asymmetric and match the algorithm. Its key ID is the
    /// RFC 7638 thumbprint.
    pub fn new(algorithm: Algorithm, key: EncodingKey) -> Result<Self, ConfigError> {
        let mut jwk = Jwk::from_encoding_key(&key, algorithm).map_err(ConfigError::SigningKey)?;
        check_public(&jwk)?;
        let kid = jwk
            .thumbprint(ThumbprintHash::SHA256)
            .map_err(ConfigError::SigningKey)?;
        jwk.common.key_id = Some(kid.clone());
        jwk.common.public_key_use = Some(PublicKeyUse::Signature);
        let mut header = Header::new(algorithm);
        header.kid = Some(kid);
        // Reject a mismatched key at startup instead of at the first login.
        encode(&header, &(), &key).map_err(ConfigError::SigningKey)?;
        Ok(Self {
            header,
            key,
            jwks: JwkSet { keys: vec![jwk] },
        })
    }

    /// Also publish a retired or upcoming public key during rotation.
    pub fn with_public_key(mut self, jwk: Jwk) -> Result<Self, ConfigError> {
        check_public(&jwk)?;
        let kid = jwk.common.key_id.as_deref();
        if kid.is_none_or(|kid| self.jwks.find(kid).is_some()) {
            return Err(ConfigError::KeyId);
        }
        self.jwks.keys.push(jwk);
        Ok(self)
    }
}

/// These key types have no fields for private parameters.
fn check_public(jwk: &Jwk) -> Result<(), ConfigError> {
    match jwk.algorithm {
        AlgorithmParameters::RSA(_)
        | AlgorithmParameters::EllipticCurve(_)
        | AlgorithmParameters::OctetKeyPair(_) => Ok(()),
        _ => Err(ConfigError::SymmetricKey),
    }
}

impl<S: Store> Issuer<S> {
    /// Enable ID tokens, UserInfo, discovery and the key set.
    #[must_use]
    pub fn with_oidc(mut self, signer: OidcSigner) -> Self {
        self.oidc = Some(signer);
        self
    }

    /// Discovery document, or None while OpenID Connect is disabled.
    pub fn openid_configuration(&self) -> Option<OpenIdConfiguration> {
        let signer = self.oidc.as_ref()?;
        Some(OpenIdConfiguration {
            oauth: self.metadata(),
            jwks_uri: format!("{}/oauth/jwks", self.base),
            userinfo_endpoint: format!("{}/oauth/userinfo", self.base),
            scopes_supported: strings(&[OPENID]),
            subject_types_supported: strings(&["public"]),
            id_token_signing_alg_values_supported: vec![signer.header.alg],
            claims_supported: strings(&["iss", "sub", "aud", "exp", "iat", "nonce", "auth_time"]),
            request_parameter_supported: false,
            request_uri_parameter_supported: false,
        })
    }

    /// Public signing keys, or None while OpenID Connect is disabled.
    pub fn jwks(&self) -> Option<&JwkSet> {
        self.oidc.as_ref().map(|signer| &signer.jwks)
    }

    /// The signer, if enabled and requested by these scopes.
    pub(crate) fn openid(&self, scopes: &[String]) -> Option<&OidcSigner> {
        self.oidc
            .as_ref()
            .filter(|_| scopes.iter().any(|scope| scope == OPENID))
    }

    pub(crate) fn id_token(
        &self,
        grant: &Grant,
        nonce: Option<String>,
        now_ms: i64,
    ) -> Result<Option<String>> {
        let (Some(signer), Some(sub)) = (self.openid(&grant.scopes), &grant.user_id) else {
            return Ok(None);
        };
        if sub.len() > 255 || !sub.is_ascii() {
            return Err(IssuerError::server_error(
                "user ID is not a valid OpenID Connect subject",
            ));
        }
        let iat = now_ms / 1000;
        let claims = IdClaims {
            iss: &self.base,
            sub,
            aud: &grant.client_id,
            iat,
            exp: iat + i64::from(self.lifetimes.access_secs),
            nonce,
            auth_time: grant.auth_time,
        };
        encode(&signer.header, &claims, &signer.key)
            .map(Some)
            .map_err(|e| IssuerError::server_error("could not sign the ID token").with_source(e))
    }

    /// Resolve an access token presented at the UserInfo endpoint.
    pub async fn userinfo(&self, token: &str, now_ms: i64) -> Result<UserInfo> {
        if self.oidc.is_none() {
            return Err(IssuerError::invalid_request(
                "OpenID Connect is not enabled",
            ));
        }
        let grant = self
            .store
            .resolve_access(digest(token), now_ms)
            .await?
            .ok_or_else(|| IssuerError::invalid_token("invalid or inactive access token"))?
            .grant;
        match grant.user_id {
            Some(sub) if grant.scopes.iter().any(|scope| scope == OPENID) => Ok(UserInfo {
                sub,
                claims: Default::default(),
                scopes: grant.scopes,
            }),
            _ => Err(IssuerError::insufficient_scope(
                "a user token with the openid scope is required",
            )),
        }
    }
}
