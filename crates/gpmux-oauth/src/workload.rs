//! RFC 7523 JWT bearer grant for workload federation.
use crate::{
    ACCESS_TOKEN_TYPE, Client, Grant, GrantType, Issuer, IssuerError, Result, Store, TokenRequest,
    TokenResponse, Workload,
    helpers::{digest, narrow_resources, narrow_scopes, required, secret},
    oidc::OPENID,
    store,
};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation,
    dangerous::insecure_decode_claims,
    decode, decode_header,
    jwk::{AlgorithmParameters, EllipticCurve, Jwk, KeyOperations, PublicKeyUse},
};
use serde::Deserialize;
use serde_json::{Map, Value};

const LEEWAY_SECS: f64 = 60.0;

#[derive(Deserialize)]
struct UnverifiedIssuer {
    iss: String,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    exp: f64,
    nbf: Option<f64>,
    iat: Option<f64>,
    jti: Option<String>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

fn rejected() -> IssuerError {
    IssuerError::invalid_grant("assertion rejected")
}

/// A verified assertion with the workload it was matched to.
struct Assertion {
    workload: Workload,
    /// Unix seconds.
    exp: f64,
    replay_key: store::Digest,
}

impl<S: Store> Issuer<S> {
    pub(crate) async fn workload_token(
        &self,
        authorization: Option<&str>,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let token = required(r.assertion.as_deref(), "assertion")?;
        let assertion = self.verify_assertion(token, now_ms).await?;
        // The assertion already selects a client, so a public one may omit its ID.
        let client_id = match (authorization, r.client_id.as_deref()) {
            (None, None) => Some(assertion.workload.client_id.as_str()),
            (_, id) => id,
        };
        let client = self
            .authenticate_client(authorization, client_id, r.client_secret.as_deref())
            .await?;
        self.issue_workload(client, r, assertion, i64::MAX, now_ms)
            .await
    }

    /// The issued token never outlives the assertion.
    pub(crate) async fn exchange_workload(
        &self,
        client: Client,
        r: &TokenRequest,
        token: &str,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let assertion = self.verify_assertion(token, now_ms).await?;
        let deadline_ms = (assertion.exp * 1000.0) as i64;
        if deadline_ms <= now_ms {
            return Err(rejected());
        }
        let mut response = self
            .issue_workload(client, r, assertion, deadline_ms, now_ms)
            .await?;
        response.issued_token_type = Some(ACCESS_TOKEN_TYPE.to_owned());
        Ok(response)
    }

    async fn issue_workload(
        &self,
        client: Client,
        r: &TokenRequest,
        assertion: Assertion,
        deadline_ms: i64,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let workload = assertion.workload;
        if client.id != workload.client_id {
            return Err(rejected());
        }
        client.check_grant(GrantType::JwtBearer)?;
        let grant = Grant {
            id: secret()?,
            user_id: Some(workload.user_id),
            actor: None,
            nonce: None,
            auth_time: None,
            client_id: client.id,
            scopes: narrow_scopes(&r.scope, &workload.scopes)?,
            resources: narrow_resources(&r.resource, &workload.resources)?,
        };
        if grant.scopes.iter().any(|scope| scope == OPENID) {
            return Err(IssuerError::invalid_scope(
                "workload tokens cannot grant openid",
            ));
        }
        self.allow_grant(&grant).await?;
        let (mut access, mut response) = self.access_token(grant, now_ms)?;
        if deadline_ms < access.expires_at_ms {
            access.expires_at_ms = deadline_ms;
            response.expires_in = (deadline_ms - now_ms) / 1000;
        }
        let expires_at_ms = ((assertion.exp + LEEWAY_SECS) * 1000.0).ceil() as i64;
        if !self
            .store
            .redeem_assertion(assertion.replay_key, expires_at_ms, access)
            .await?
        {
            return Err(rejected());
        }
        Ok(response)
    }

    async fn verify_assertion(&self, assertion: &str, now_ms: i64) -> Result<Assertion> {
        // The unverified issuer only selects which trusted keys to try.
        let UnverifiedIssuer { iss } =
            insecure_decode_claims(assertion).map_err(|e| rejected().with_source(e))?;
        let trusted = self
            .store
            .trusted_issuer(&iss)
            .await?
            .ok_or_else(rejected)?;
        let header = decode_header(assertion).map_err(|e| rejected().with_source(e))?;
        let jwk = match (&header.kid, trusted.jwks.keys.as_slice()) {
            (Some(kid), _) => trusted.jwks.find(kid),
            (None, [only]) => Some(only),
            _ => None,
        }
        .ok_or_else(rejected)?;
        let algorithm = verification_algorithm(jwk).ok_or_else(rejected)?;
        let key = DecodingKey::from_jwk(jwk).map_err(|e| rejected().with_source(e))?;

        let mut validation = Validation::new(algorithm);
        validation.set_required_spec_claims(&["iss", "sub", "aud", "exp"]);
        validation.set_issuer(&[&trusted.issuer]);
        validation.set_audience(&[self.base.clone(), format!("{}/oauth/token", self.base)]);
        // The library reads the system clock; the host's clock is checked below.
        validation.validate_exp = false;
        let claims = decode::<Claims>(assertion, &key, &validation)
            .map_err(|e| rejected().with_source(e))?
            .claims;
        let now = now_ms as f64 / 1000.0;
        if claims.exp + LEEWAY_SECS <= now
            || [claims.nbf, claims.iat]
                .into_iter()
                .flatten()
                .any(|start| start > now + LEEWAY_SECS)
        {
            return Err(rejected());
        }
        let workload = trusted
            .workloads
            .into_iter()
            .find(|w| {
                w.subject == claims.sub
                    && w.claims
                        .iter()
                        .all(|(name, value)| claims.rest.get(name) == Some(value))
            })
            .ok_or_else(rejected)?;
        // The signed part identifies an assertion even if its signature is malleable.
        let replay_key = match claims.jti {
            Some(jti) => digest(&format!("{}\n{jti}", claims.iss)),
            None => digest(assertion.rsplit_once('.').map_or(assertion, |(m, _)| m)),
        };
        Ok(Assertion {
            workload,
            exp: claims.exp,
            replay_key,
        })
    }
}

// The issuer's public key selects the algorithm. A missing alg on an RSA
// discovery key defaults to RS256, never to an algorithm from the assertion.
fn verification_algorithm(jwk: &Jwk) -> Option<Algorithm> {
    if jwk
        .common
        .public_key_use
        .as_ref()
        .is_some_and(|usage| *usage != PublicKeyUse::Signature)
        || jwk
            .common
            .key_operations
            .as_ref()
            .is_some_and(|ops| !ops.contains(&KeyOperations::Verify))
    {
        return None;
    }
    let alg = match &jwk.algorithm {
        AlgorithmParameters::RSA(_) => match jwk.common.key_algorithm {
            Some(key_alg) => match Algorithm::try_from(key_alg).ok()? {
                alg @ (Algorithm::RS256
                | Algorithm::RS384
                | Algorithm::RS512
                | Algorithm::PS256
                | Algorithm::PS384
                | Algorithm::PS512) => alg,
                _ => return None,
            },
            None => Algorithm::RS256,
        },
        AlgorithmParameters::EllipticCurve(k) => match k.curve {
            EllipticCurve::P256 => Algorithm::ES256,
            EllipticCurve::P384 => Algorithm::ES384,
            _ => return None,
        },
        AlgorithmParameters::OctetKeyPair(k) if k.curve == EllipticCurve::Ed25519 => {
            Algorithm::EdDSA
        }
        _ => return None,
    };
    jwk.common
        .key_algorithm
        .is_none_or(|declared| declared == alg.into())
        .then_some(alg)
}
