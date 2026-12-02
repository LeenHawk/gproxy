//! Sign-in and refresh with a DPoP-bound refresh token (RFC 9449).
//!
//! OpenCode `google-ai-plan.ts` (`authorize`, `signIn`, `refresh`, `post`)
//! and `oauth/dpop.ts`: the login mints a P-256 device key; every call to the
//! token endpoint carries `DPoP: <ES256 JWT>` whose header holds the public
//! JWK and whose claims are `jti`, `htm`, `htu` (the URL without query),
//! `iat` and, once Google asked for one, `nonce`. The code exchange's `jti` is
//! the base64url SHA-256 of the code. A refresh is retried once for each of
//! the two recoverable refusals: `use_dpop_nonce` with the `DPoP-Nonce` the
//! answer carries, and `invalid_dpop_proof` with `iat` taken from the
//! answer's `Date`, for a clock running ahead of Google's. The login refreshes
//! once right away, as Google asks, so a bad key fails at sign-in rather than
//! an hour later.

use super::{DEFAULT_REDIRECT_URI, GoogleAiPlan, GoogleAiPlanConfig, QUOTA_SCOPE};
use crate::OutboundClient;
use crate::channel::{read_body, retry_after};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gproxy_protocol::capability::CapabilityFuture;
use gproxy_protocol::{HttpBody, WireResponse, connection::Bytes};
use gproxy_upstream::{
    AuthorizationCode, AuthorizationRequest, AuthorizationStart, CredentialRefresh,
    CredentialUpdate, LoginContext, OAuthAuthorizationCode, OAuthCredential, RefreshContext,
    UpstreamError, UpstreamFuture,
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const ISSUERS: [&str; 2] = ["https://accounts.google.com", "accounts.google.com"];
// Keys in `provider_secrets` (and, during the login, `provider_state`).
const DPOP_KEY: &str = "dpop_key";
const DPOP_NONCE: &str = "dpop_nonce";
const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";
const USER_AGENT: &str = "user_agent";
const OIDC_NONCE: &str = "oidc_nonce";

fn invalid(message: impl Into<String>) -> UpstreamError {
    UpstreamError::InvalidResponse(message.into())
}

fn random(bytes: usize) -> Result<Vec<u8>, UpstreamError> {
    let mut out = vec![0; bytes];
    getrandom::fill(&mut out)
        .map_err(|_| UpstreamError::Host("Google AI plan: randomness unavailable".into()))?;
    Ok(out)
}

fn now_s() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn new_key() -> Result<SigningKey, UpstreamError> {
    // A uniformly random 32-byte string is a valid scalar with overwhelming
    // probability; the loop covers the rest.
    loop {
        if let Ok(key) = SigningKey::from_slice(&random(32)?) {
            return Ok(key);
        }
    }
}

fn encode_key(key: &SigningKey) -> Value {
    Value::String(URL_SAFE_NO_PAD.encode(key.to_bytes()))
}

fn decode_key(value: Option<&Value>) -> Result<SigningKey, UpstreamError> {
    let bytes = value
        .and_then(Value::as_str)
        .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
        .ok_or(UpstreamError::InvalidCredential)?;
    SigningKey::from_slice(&bytes).map_err(|_| UpstreamError::InvalidCredential)
}

/// One DPoP proof for a POST to `url`.
fn proof(
    key: &SigningKey,
    url: &str,
    jti: &str,
    iat: i64,
    nonce: Option<&str>,
) -> Result<String, UpstreamError> {
    let point = key.verifying_key().to_sec1_point(false);
    let bytes = point.as_bytes();
    if bytes.len() != 65 {
        return Err(UpstreamError::InvalidCredential);
    }
    let jwk = json!({
        "kty": "EC",
        "crv": "P-256",
        "x": URL_SAFE_NO_PAD.encode(&bytes[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&bytes[33..65]),
    });
    let htu = url.split(['?', '#']).next().unwrap_or(url);
    let mut claims = json!({ "jti": jti, "htm": "POST", "htu": htu, "iat": iat });
    if let Some(nonce) = nonce {
        claims["nonce"] = Value::String(nonce.to_owned());
    }
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let signing = format!(
        "{}.{}",
        part(&json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": jwk })),
        part(&claims)
    );
    let signature: Signature = key.sign(signing.as_bytes());
    Ok(format!(
        "{signing}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    fn component(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }
    pairs
        .iter()
        .map(|(name, value)| format!("{}={}", component(name), component(value)))
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes()
}

/// What one token call answered.
struct TokenAnswer {
    status: StatusCode,
    body: Bytes,
    error: Option<String>,
    nonce: Option<String>,
    /// Google's clock, in Unix seconds, from the `Date` header.
    server_time: Option<i64>,
}

struct Client<'a> {
    token_url: &'a str,
    id: &'a str,
    secret: &'a str,
    user_agent: &'a str,
}

struct Proof<'a> {
    key: &'a SigningKey,
    jti: String,
    nonce: Option<String>,
    iat: Option<i64>,
}

async fn token_call(
    http: &dyn OutboundClient,
    client: &Client<'_>,
    pairs: &[(&str, &str)],
    dpop: &Proof<'_>,
) -> Result<TokenAnswer, UpstreamError> {
    let iat = dpop.iat.unwrap_or_else(now_s);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_str(client.user_agent)
            .map_err(|_| UpstreamError::InvalidConfig("user_agent".into()))?,
    );
    headers.insert(
        "dpop",
        HeaderValue::from_str(&proof(
            dpop.key,
            client.token_url,
            &dpop.jti,
            iat,
            dpop.nonce.as_deref(),
        )?)
        .map_err(|_| UpstreamError::InvalidCredential)?,
    );
    let mut all = pairs.to_vec();
    all.push(("client_id", client.id));
    all.push(("client_secret", client.secret));
    let mut builder = http::Request::builder()
        .method(Method::POST)
        .uri(client.token_url);
    if let Some(map) = builder.headers_mut() {
        *map = headers;
    }
    let request = builder
        .body(HttpBody::Bytes(Bytes::from(form(&all))))
        .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))?;
    let WireResponse {
        status,
        headers,
        body,
    } = http.send(request).await?;
    let body = read_body(body).await?;
    let error = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_owned));
    let nonce = headers
        .get("dpop-nonce")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    // `retry_after` reads an HTTP-date relative to `now`; at zero that is the
    // date itself.
    let server_time = headers.get(header::DATE).and_then(|date| {
        let mut probe = HeaderMap::new();
        probe.insert(header::RETRY_AFTER, date.clone());
        retry_after(&probe, 0).and_then(|at| i64::try_from(at.as_secs()).ok())
    });
    Ok(TokenAnswer {
        status,
        body,
        error,
        nonce,
        server_time,
    })
}

struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    scopes: Vec<String>,
    expires_at_ms: i64,
}

fn tokens(answer: &TokenAnswer) -> Result<Tokens, UpstreamError> {
    if !answer.status.is_success() {
        return Err(UpstreamError::UpstreamResponse {
            status: answer.status,
            body: answer.body.clone(),
        });
    }
    let value: Value = serde_json::from_slice(&answer.body)
        .map_err(|error| invalid(format!("Google token response JSON: {error}")))?;
    let text = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_i64)
        .unwrap_or(3_600);
    Ok(Tokens {
        access_token: text("access_token")
            .ok_or_else(|| invalid("Google token response has no access_token"))?,
        refresh_token: text("refresh_token"),
        id_token: text("id_token"),
        scopes: text("scope")
            .map(|scope| scope.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
        expires_at_ms: now_s()
            .saturating_add(expires_in.max(0))
            .saturating_mul(1_000),
    })
}

/// The refresh grant with its two retries. Returns the tokens and the nonce
/// to keep for the next refresh.
async fn refresh_grant(
    http: &dyn OutboundClient,
    client: &Client<'_>,
    key: &SigningKey,
    refresh_token: &str,
    nonce: Option<String>,
) -> Result<(Tokens, Option<String>), UpstreamError> {
    let pairs = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    let mut dpop = Proof {
        key,
        jti: URL_SAFE_NO_PAD.encode(random(24)?),
        nonce,
        iat: None,
    };
    let mut answer = token_call(http, client, &pairs, &dpop).await?;
    for _ in 0..2 {
        match answer.error.as_deref() {
            Some("use_dpop_nonce")
                if answer.nonce.is_some() && answer.nonce != dpop.nonce =>
            {
                dpop.nonce = answer.nonce.clone();
            }
            Some("invalid_dpop_proof") if dpop.iat.is_none() && answer.server_time.is_some() => {
                dpop.iat = answer.server_time;
            }
            _ => break,
        }
        dpop.jti = URL_SAFE_NO_PAD.encode(random(24)?);
        answer = token_call(http, client, &pairs, &dpop).await?;
    }
    // Only `invalid_grant` is this account's grant gone for good; a refused
    // client concerns every account on it and stays retryable.
    if answer.status.is_client_error() && answer.error.as_deref() == Some("invalid_grant") {
        return Err(UpstreamError::RefreshRejected("invalid_grant".into()));
    }
    let tokens = tokens(&answer)?;
    Ok((tokens, answer.nonce.or(dpop.nonce)))
}

/// The id token's claims, unverified: it came straight from Google's token
/// endpoint over TLS (OpenID Connect Core §3.1.3.7).
fn claims(id_token: &str) -> Option<Value> {
    let payload = id_token.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()
}

fn state_text<'a>(state: &'a BTreeMap<String, Value>, name: &str) -> Option<&'a str> {
    state.get(name).and_then(Value::as_str)
}

impl OAuthAuthorizationCode for GoogleAiPlan {
    fn authorize<'a>(
        &'a self,
        context: LoginContext<'a>,
        request: AuthorizationRequest<'a>,
    ) -> UpstreamFuture<'a, AuthorizationStart> {
        Box::pin(async move {
            let config = GoogleAiPlanConfig::from_view(context.provider)?;
            let (client_id, client_secret, user_agent) = config.login_client(context.variant);
            let redirect_uri = match request.redirect_uri.trim() {
                "" => DEFAULT_REDIRECT_URI,
                given => given,
            };
            let nonce = URL_SAFE_NO_PAD.encode(random(32)?);
            let scope = format!("openid email profile {QUOTA_SCOPE}");
            // Google sends a refresh token only with fresh consent, and the
            // account may already have approved this client elsewhere.
            let query = String::from_utf8(form(&[
                ("client_id", &client_id),
                ("redirect_uri", redirect_uri),
                ("response_type", "code"),
                ("scope", &scope),
                ("access_type", "offline"),
                ("prompt", "consent"),
                ("code_challenge", request.code_challenge),
                ("code_challenge_method", "S256"),
                ("state", request.state),
                ("nonce", &nonce),
            ]))
            .unwrap_or_default();
            let mut provider_state = BTreeMap::new();
            provider_state.insert(DPOP_KEY.into(), encode_key(&new_key()?));
            provider_state.insert(OIDC_NONCE.into(), Value::String(nonce));
            provider_state.insert(CLIENT_ID.into(), Value::String(client_id));
            provider_state.insert(CLIENT_SECRET.into(), Value::String(client_secret));
            provider_state.insert(USER_AGENT.into(), Value::String(user_agent));
            Ok(AuthorizationStart {
                authorize_url: format!("{}?{query}", config.authorize_url().trim_end_matches('?')),
                redirect_uri: redirect_uri.to_owned(),
                provider_state,
            })
        })
    }

    fn exchange<'a>(
        &'a self,
        context: LoginContext<'a>,
        grant: AuthorizationCode<'a>,
    ) -> UpstreamFuture<'a, OAuthCredential> {
        Box::pin(async move {
            let config = GoogleAiPlanConfig::from_view(context.provider)?;
            let state = grant.provider_state;
            let key = decode_key(state.get(DPOP_KEY))?;
            let client = Client {
                token_url: config.token_url(),
                id: state_text(state, CLIENT_ID).unwrap_or(super::OPENCODE.client_id),
                secret: state_text(state, CLIENT_SECRET).unwrap_or(super::OPENCODE.client_secret),
                user_agent: config.request_user_agent(state_text(state, USER_AGENT)),
            };
            let redirect_uri = match grant.redirect_uri.trim() {
                "" => DEFAULT_REDIRECT_URI,
                given => given,
            };
            // A code is single-use, and the proof's jti is derived from it,
            // so this call is never retried.
            let dpop = Proof {
                key: &key,
                jti: URL_SAFE_NO_PAD.encode(Sha256::digest(grant.code.as_bytes())),
                nonce: None,
                iat: None,
            };
            let answer = token_call(
                context.client,
                &client,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", grant.code),
                    ("code_verifier", grant.code_verifier),
                    ("redirect_uri", redirect_uri),
                ],
                &dpop,
            )
            .await?;
            let first = tokens(&answer)?;
            let refresh_token = first.refresh_token.ok_or_else(|| {
                invalid("Google returned no refresh token; sign in again and approve access")
            })?;
            if !first.scopes.iter().any(|scope| scope == QUOTA_SCOPE) {
                return Err(invalid(
                    "Google did not grant the per-user quota scope; sign in again and approve access to the plan",
                ));
            }
            let claims = first
                .id_token
                .as_deref()
                .and_then(claims)
                .ok_or_else(|| invalid("Google returned no readable id_token"))?;
            let claim = |name: &str| claims.get(name).and_then(Value::as_str);
            if !claim("iss").is_some_and(|iss| ISSUERS.contains(&iss))
                || claim("aud") != Some(client.id)
                || claim("nonce") != state_text(state, OIDC_NONCE)
            {
                return Err(invalid("Google returned an unexpected identity; sign in again"));
            }
            // Sign-in and refresh use separate server nonces (OpenClaw
            // `plan-oauth.ts`), so the exchange's is not carried over; the
            // first refresh learns its own through `use_dpop_nonce`.
            let (renewed, nonce) =
                refresh_grant(context.client, &client, &key, &refresh_token, None).await?;
            let mut provider_fields = BTreeMap::new();
            if let Some(email) = claim("email") {
                provider_fields.insert("email".into(), Value::String(email.to_owned()));
            }
            if let Some(sub) = claim("sub") {
                provider_fields.insert("sub".into(), Value::String(sub.to_owned()));
            }
            let mut provider_secrets = BTreeMap::new();
            provider_secrets.insert(DPOP_KEY.into(), encode_key(&key));
            provider_secrets.insert(CLIENT_ID.into(), Value::String(client.id.to_owned()));
            provider_secrets.insert(CLIENT_SECRET.into(), Value::String(client.secret.to_owned()));
            provider_secrets.insert(USER_AGENT.into(), Value::String(client.user_agent.to_owned()));
            if let Some(nonce) = nonce {
                provider_secrets.insert(DPOP_NONCE.into(), Value::String(nonce));
            }
            Ok(OAuthCredential {
                access_token: renewed.access_token,
                refresh_token: Some(renewed.refresh_token.unwrap_or(refresh_token)),
                id_token: renewed.id_token.or(first.id_token),
                token_type: Some("Bearer".into()),
                scopes: if renewed.scopes.is_empty() {
                    first.scopes
                } else {
                    renewed.scopes
                },
                expires_at_ms: Some(renewed.expires_at_ms),
                refresh_expires_at_ms: None,
                provider_fields,
                provider_secrets,
            })
        })
    }
}

impl CredentialRefresh for GoogleAiPlan {
    fn refresh<'a>(
        &'a self,
        context: RefreshContext<'a>,
    ) -> CapabilityFuture<'a, Result<CredentialUpdate, UpstreamError>> {
        Box::pin(async move {
            let config = GoogleAiPlanConfig::from_view(context.provider)?;
            let mut credential: OAuthCredential =
                serde_json::from_value(context.credential.secret.clone())
                    .map_err(|_| UpstreamError::InvalidCredential)?;
            let refresh_token = credential
                .refresh_token
                .clone()
                .filter(|token| !token.trim().is_empty())
                .ok_or_else(|| {
                    UpstreamError::RefreshRejected("credential has no refresh token".into())
                })?;
            let secrets = &credential.provider_secrets;
            let key = decode_key(secrets.get(DPOP_KEY))?;
            // The refresh token is bound to the client that signed in, so the
            // stored client is used rather than a preset or config default.
            let client = Client {
                token_url: config.token_url(),
                id: state_text(secrets, CLIENT_ID).unwrap_or(super::OPENCODE.client_id),
                secret: state_text(secrets, CLIENT_SECRET).unwrap_or(super::OPENCODE.client_secret),
                user_agent: config.request_user_agent(state_text(secrets, USER_AGENT)),
            };
            let nonce = state_text(secrets, DPOP_NONCE).map(str::to_owned);
            let (renewed, nonce) =
                refresh_grant(context.client, &client, &key, &refresh_token, nonce).await?;
            credential.access_token = renewed.access_token;
            if let Some(rotated) = renewed.refresh_token {
                credential.refresh_token = Some(rotated);
            }
            if renewed.id_token.is_some() {
                credential.id_token = renewed.id_token;
            }
            if !renewed.scopes.is_empty() {
                credential.scopes = renewed.scopes;
            }
            credential.expires_at_ms = Some(renewed.expires_at_ms);
            match nonce {
                Some(nonce) => credential
                    .provider_secrets
                    .insert(DPOP_NONCE.into(), Value::String(nonce)),
                None => credential.provider_secrets.remove(DPOP_NONCE),
            };
            Ok(CredentialUpdate {
                expires_at_ms: credential.expires_at_ms,
                secret: serde_json::to_value(&credential)
                    .map_err(|error| invalid(error.to_string()))?,
                metadata: None,
            })
        })
    }
}
