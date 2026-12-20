//! Workload Identity Federation as a service account, with this gateway as
//! its own OIDC issuer.
//!
//! Wire facts are from Anthropic's "Workload Identity Federation" guide and
//! its reference page (`upstream_docs/claude/docs/`). A `federation`
//! credential holds a P-256 private key, not a bearer. Each exchange signs a
//! fresh ES256 JWT (`kid` in the header; `iss`, `sub`, `iat`, `exp`, `jti`
//! and, when set, `aud` in the claims) and posts it as a
//! `urn:ietf:params:oauth:grant-type:jwt-bearer` grant to
//! `{base_url}/v1/oauth/token`. The answer is a short-lived
//! `sk-ant-oat01-...` token that goes out as `Authorization: Bearer`.
//!
//! The issuer is registered in the Claude Console with the `inline` JWKS
//! source, where Anthropic never connects to the issuer URL and only compares
//! it with `iss` as a string. So nothing has to be served: the operator
//! pastes the issuer string and the public JWK once, and
//! [`complete`] is what produces both, in the credential's public metadata
//! under [`METADATA_KEY`].
//!
//! The exchange is a [`CredentialRefresh`], as for a Vertex service-account
//! key: the host runs it under a lease and stores the result; `prepare` only
//! reads the token the last exchange stored.

use super::Claudeapi;
use super::request::{api_key as field, base_url};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use gproxy_protocol::{HttpBody, WireResponse, connection::Bytes};
use gproxy_upstream::{
    CredentialMaterial, CredentialRefresh, CredentialUpdate, CredentialView, RefreshContext,
    RefreshReason, UpstreamError, UpstreamFuture,
};
use http::{HeaderValue, Method, StatusCode, header};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Map, Value, json};

/// The stored credential type, next to `api_key`.
pub const FEDERATION_KIND: &str = "federation";
/// The metadata key holding the public values an operator registers in the
/// Claude Console.
pub const METADATA_KEY: &str = "federation";

const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
/// An issuer accepts assertions valid for at most an hour unless it is
/// configured otherwise, and the minted token lives at most twice the
/// assertion's remaining lifetime, so the full hour is asked for.
const ASSERTION_TTL_SECONDS: i64 = 3_600;
/// Anthropic allows 30 seconds of clock skew and refuses an `iat` in the
/// future. Dating the assertion this far back lets a host clock that runs
/// fast by up to a minute still pass.
const ASSERTION_BACKDATE_SECONDS: i64 = 30;
/// The host's ordinary renewal margin, kept for tokens that live long enough.
const REFRESH_MARGIN_MS: i64 = 300_000;
const DEFAULT_SUBJECT: &str = "gproxy";
/// The secret fields an exchange writes; new material never carries them.
const MINTED_FIELDS: &[&str] = &["access_token", "expires_at_ms", "issued_at_ms"];
/// Settings that are identifiers rather than secrets, with the prefix
/// Anthropic gives each.
const ID_FIELDS: &[(&str, Option<&str>)] = &[
    ("federation_rule_id", Some("fdrl_")),
    ("organization_id", None),
    ("service_account_id", Some("svac_")),
    ("workspace_id", Some("wrkspc_")),
];

fn invalid_request(message: impl Into<String>) -> UpstreamError {
    UpstreamError::InvalidRequest(message.into())
}

fn unix_seconds() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

fn random_hex(bytes: usize) -> Result<String, UpstreamError> {
    let mut out = vec![0_u8; bytes];
    getrandom::fill(&mut out)
        .map_err(|error| UpstreamError::Host(format!("randomness unavailable: {error}")))?;
    Ok(out.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(super) fn is_federation(credential: &CredentialView<'_>) -> bool {
    credential.auth_kind == FEDERATION_KIND
}

/// PKCS#8 (`BEGIN PRIVATE KEY`) is what this channel writes; SEC1
/// (`BEGIN EC PRIVATE KEY`), which `openssl ecparam -genkey` prints, is read
/// too. A key pasted through a shell often arrives with literal `\n`.
fn parse_key(pem: &str) -> Result<SigningKey, UpstreamError> {
    use p256::pkcs8::DecodePrivateKey as _;
    let pem = pem.replace("\\n", "\n");
    let pem = pem.trim();
    SigningKey::from_pkcs8_pem(pem)
        .ok()
        .or_else(|| {
            p256::SecretKey::from_sec1_pem(pem)
                .ok()
                .map(|key| SigningKey::from(&key))
        })
        .ok_or_else(|| {
            invalid_request(
                "private_key: expected a P-256 (prime256v1) private key in PKCS#8 PEM",
            )
        })
}

fn generate_key() -> Result<(SigningKey, String), UpstreamError> {
    use p256::pkcs8::{EncodePrivateKey as _, LineEnding};
    // A uniformly random 32-byte string is a valid scalar with overwhelming
    // probability; the loop covers the rest.
    let key = loop {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|error| UpstreamError::Host(format!("randomness unavailable: {error}")))?;
        if let Ok(key) = SigningKey::from_slice(&bytes) {
            break key;
        }
    };
    let pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|error| UpstreamError::Host(format!("private key encoding: {error}")))?;
    Ok((key, pem.to_string()))
}

/// The public half as the JWK an `inline` JWKS `keys` array takes.
fn jwk(key: &SigningKey, key_id: &str) -> Result<Value, UpstreamError> {
    let point = key.verifying_key().to_sec1_point(false);
    let bytes = point.as_bytes();
    if bytes.len() != 65 {
        return Err(UpstreamError::InvalidCredential);
    }
    Ok(json!({
        "kty": "EC",
        "crv": "P-256",
        "x": URL_SAFE_NO_PAD.encode(&bytes[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&bytes[33..65]),
        "kid": key_id,
        "alg": "ES256",
        "use": "sig",
    }))
}

/// What the operator registers in the Claude Console, plus the identifiers
/// the credential was given. None of it is secret.
fn public_facts(secret: &Value, key: &SigningKey) -> Result<Value, UpstreamError> {
    let mut facts = Map::new();
    for name in ["issuer", "subject", "audience"] {
        if let Some(value) = field(secret, name) {
            facts.insert(name.into(), value.into());
        }
    }
    let key_id = field(secret, "key_id").ok_or(UpstreamError::InvalidCredential)?;
    facts.insert("jwk".into(), jwk(key, key_id)?);
    for (name, _) in ID_FIELDS {
        if let Some(value) = field(secret, name) {
            facts.insert((*name).into(), value.into());
        }
    }
    Ok(Value::Object(facts))
}

/// Turn what an operator supplied into the secret that is stored.
///
/// A secret with a private key is the whole credential. One without is, for
/// a new credential, a request to generate the key (with a random `kid`
/// unless one is given); for an existing credential it is an edit of the
/// stored secret, changing only the fields it names, where `null` or an
/// empty string removes one. `issuer` and `subject` default to the stored
/// ones, then to a random `https://` string and `gproxy`. A minted token
/// never survives new material, so the next request exchanges again under
/// the new settings.
pub(super) fn complete(
    auth_kind: &str,
    secret: &Value,
    current: Option<&Value>,
) -> Result<Option<CredentialMaterial>, UpstreamError> {
    if auth_kind != FEDERATION_KIND {
        return Ok(None);
    }
    let supplied = secret
        .as_object()
        .ok_or_else(|| invalid_request("a federation credential is a JSON object"))?;
    let stored = |name: &str| current.and_then(|current| field(current, name).map(str::to_owned));
    let mut out = match current.and_then(Value::as_object) {
        Some(current)
            if field(secret, "private_key").is_none()
                && stored("private_key").is_some_and(|pem| parse_key(&pem).is_ok()) =>
        {
            current.clone()
        }
        _ => Map::new(),
    };
    for (name, value) in supplied {
        match value {
            Value::Null => {
                out.remove(name);
            }
            Value::String(text) if text.trim().is_empty() => {
                out.remove(name);
            }
            Value::String(text) => {
                out.insert(name.clone(), Value::String(text.trim().to_owned()));
            }
            other => {
                out.insert(name.clone(), other.clone());
            }
        }
    }
    for name in MINTED_FIELDS {
        out.remove(*name);
    }
    for name in ["private_key", "key_id", "issuer", "subject", "audience"] {
        if out.get(name).is_some_and(|value| !value.is_string()) {
            return Err(invalid_request(format!("{name}: expected a string")));
        }
    }

    let key = match out.get("private_key").and_then(Value::as_str) {
        Some(pem) => {
            let pem = pem.replace("\\n", "\n");
            let key = parse_key(&pem)?;
            out.insert("private_key".into(), Value::String(pem));
            key
        }
        None => {
            let (key, pem) = generate_key()?;
            out.insert("private_key".into(), Value::String(pem));
            key
        }
    };
    if !out.contains_key("key_id") {
        out.insert(
            "key_id".into(),
            Value::String(format!("gproxy-{}", random_hex(8)?)),
        );
    }
    if !out.contains_key("issuer") {
        let issuer = match stored("issuer") {
            Some(issuer) => issuer,
            // Compared with `iss` as a string and never fetched in `inline`
            // mode; `.invalid` is reserved, so the name belongs to nobody.
            None => format!("https://gproxy.invalid/{}", random_hex(8)?),
        };
        out.insert("issuer".into(), Value::String(issuer));
    }
    if !out.contains_key("subject") {
        let subject = stored("subject").unwrap_or_else(|| DEFAULT_SUBJECT.to_owned());
        out.insert("subject".into(), Value::String(subject));
    }
    for (name, prefix) in ID_FIELDS {
        match out.get(*name) {
            None => {}
            Some(Value::String(value)) => {
                // The literal `default` workspace is accepted upstream but
                // deprecated; it is let through rather than refused here.
                let known = prefix.is_none_or(|prefix| value.starts_with(prefix))
                    || (*name == "workspace_id" && value == "default");
                if !known {
                    return Err(invalid_request(format!(
                        "{name}: expected an id starting with `{}`",
                        prefix.unwrap_or_default()
                    )));
                }
            }
            Some(_) => return Err(invalid_request(format!("{name}: expected a string"))),
        }
    }
    let secret = Value::Object(out);
    let facts = public_facts(&secret, &key)?;
    Ok(Some(CredentialMaterial {
        secret,
        metadata: Some(json!({ METADATA_KEY: facts })),
    }))
}

/// A federation secret must hold a key that parses; anything else is left to
/// the exchange, which names what is missing.
pub(super) fn validate_secret(secret: &Value) -> Result<(), UpstreamError> {
    match field(secret, "private_key") {
        Some(pem) => parse_key(pem).map(|_| ()),
        None => Ok(()),
    }
}

/// Whether everything an exchange needs is present. A credential is created
/// before its federation rule exists, because the rule's issuer needs the key
/// first; until the rule and organization ids are filled in there is nothing
/// to exchange.
fn ready(secret: &Value) -> bool {
    ["private_key", "federation_rule_id", "organization_id"]
        .iter()
        .all(|name| field(secret, name).is_some())
}

/// Zero schedules the first exchange through the normal refresh path. This
/// sees no `auth_kind`; `ready` needs the private key, which every completed
/// federation secret has and no API key secret does.
pub(super) fn initial_expiry(secret: &Value) -> Option<i64> {
    ready(secret).then_some(0)
}

/// The token `prepare` sends. Absent means no exchange has succeeded yet.
pub(super) fn access_token(secret: &Value) -> Result<&str, UpstreamError> {
    field(secret, "access_token").ok_or(UpstreamError::InvalidCredential)
}

struct Settings<'a> {
    key: SigningKey,
    key_id: &'a str,
    issuer: &'a str,
    subject: &'a str,
    audience: Option<&'a str>,
    federation_rule_id: &'a str,
    organization_id: &'a str,
    service_account_id: Option<&'a str>,
    workspace_id: Option<&'a str>,
}

impl<'a> Settings<'a> {
    /// A missing setting is the operator's to fill in, not a refusal by the
    /// upstream, so it is a configuration error and the credential stays
    /// alive.
    fn parse(secret: &'a Value) -> Result<Self, UpstreamError> {
        let required = |name: &str| {
            field(secret, name).ok_or_else(|| {
                UpstreamError::InvalidConfig(format!("federation credential has no `{name}`"))
            })
        };
        let key = parse_key(required("private_key")?)
            .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))?;
        Ok(Self {
            key,
            key_id: required("key_id")?,
            issuer: required("issuer")?,
            subject: required("subject")?,
            audience: field(secret, "audience"),
            federation_rule_id: required("federation_rule_id")?,
            organization_id: required("organization_id")?,
            service_account_id: field(secret, "service_account_id"),
            workspace_id: field(secret, "workspace_id"),
        })
    }

    /// A fresh assertion. `jti` makes it single-use upstream, so every
    /// exchange signs its own; a replayed one is refused as `jti_reused`.
    fn assertion(&self) -> Result<String, UpstreamError> {
        let issued = unix_seconds().saturating_sub(ASSERTION_BACKDATE_SECONDS);
        let mut claims = json!({
            "iss": self.issuer,
            "sub": self.subject,
            "iat": issued,
            "exp": issued.saturating_add(ASSERTION_TTL_SECONDS),
            "jti": random_hex(16)?,
        });
        if let Some(audience) = self.audience {
            claims["aud"] = Value::String(audience.to_owned());
        }
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let signing_input = format!(
            "{}.{}",
            part(&json!({ "alg": "ES256", "typ": "JWT", "kid": self.key_id })),
            part(&claims)
        );
        // Fixed-size `r || s`, which is the JWS form of an ECDSA signature.
        let signature: Signature = self.key.sign(signing_input.as_bytes());
        Ok(format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature.to_bytes())
        ))
    }

    fn exchange_body(&self) -> Result<Value, UpstreamError> {
        let mut body = json!({
            "grant_type": GRANT_TYPE,
            "assertion": self.assertion()?,
            "federation_rule_id": self.federation_rule_id,
            "organization_id": self.organization_id,
        });
        if let Some(id) = self.service_account_id {
            body["service_account_id"] = Value::String(id.to_owned());
        }
        if let Some(id) = self.workspace_id {
            body["workspace_id"] = Value::String(id.to_owned());
        }
        Ok(body)
    }
}

/// A refusal the upstream will repeat versus one worth retrying.
///
/// Every assertion denial is the same opaque `401 authentication_error`
/// ("Authentication failed"), and a malformed rule or workspace id is a
/// `400 invalid_request_error`. Neither changes until a person changes the
/// credential or the Console configuration, so the credential is retired
/// with the reason. A `429`, a `5xx` or anything undocumented stays
/// retryable.
fn reject(status: StatusCode, body: &[u8]) -> UpstreamError {
    if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::BAD_REQUEST) {
        return UpstreamError::UpstreamResponse {
            status,
            body: Bytes::copy_from_slice(body),
        };
    }
    let error = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| value.get("error").cloned())
        .unwrap_or_default();
    let detail = |name: &str| {
        error
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let kind = detail("type").unwrap_or("error");
    let message = detail("message").unwrap_or("no message");
    let hint = if status == StatusCode::UNAUTHORIZED {
        "; the deny reason is in the Claude Console authentication history"
    } else {
        ""
    };
    UpstreamError::RefreshRejected(format!(
        "federation token exchange refused ({} {kind}: {message}){hint}",
        status.as_u16()
    ))
}

/// A full replacement secret: the key and settings are carried over and only
/// the minted token and its times change. The public facts are written again
/// when the stored metadata no longer has them, which is how they come back
/// after a metadata edit dropped them.
fn rotate(
    credential: CredentialView<'_>,
    settings: &Settings<'_>,
    token: &Value,
) -> Result<CredentialUpdate, UpstreamError> {
    let access = field(token, "access_token").ok_or_else(|| {
        UpstreamError::InvalidResponse("token response has no access_token".into())
    })?;
    let expires_in = token
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|seconds| *seconds > 0)
        .ok_or_else(|| UpstreamError::InvalidResponse("token response has no expires_in".into()))?;
    let issued_at_ms = unix_seconds().saturating_mul(1_000);
    let expires_at_ms = issued_at_ms.saturating_add(expires_in.saturating_mul(1_000));
    let mut secret = credential.secret.clone();
    let object = secret
        .as_object_mut()
        .ok_or(UpstreamError::InvalidCredential)?;
    object.insert("access_token".into(), Value::String(access.to_owned()));
    object.insert("expires_at_ms".into(), Value::from(expires_at_ms));
    object.insert("issued_at_ms".into(), Value::from(issued_at_ms));

    let facts = public_facts(credential.secret, &settings.key)?;
    let metadata = (credential.metadata.get(METADATA_KEY) != Some(&facts)).then(|| {
        let mut metadata = credential
            .metadata
            .as_object()
            .cloned()
            .unwrap_or_default();
        metadata.insert(METADATA_KEY.into(), facts);
        Value::Object(metadata)
    });
    Ok(CredentialUpdate {
        secret,
        metadata,
        expires_at_ms: Some(expires_at_ms),
    })
}

impl CredentialRefresh for Claudeapi {
    /// Exchange again when there is no token yet or the token is inside the
    /// host's five-minute margin. A rule may mint tokens that live as little
    /// as a minute; for those the margin is half the lifetime, so a short
    /// token is not exchanged on every request.
    fn proactive_refresh_reason(
        &self,
        credential: CredentialView<'_>,
        now_ms: i64,
    ) -> Option<RefreshReason> {
        if !is_federation(&credential) || !ready(credential.secret) {
            return None;
        }
        let secret = credential.secret;
        let stamp = |name: &str| secret.get(name).and_then(Value::as_i64);
        let Some(expires) = credential
            .expires_at_ms
            .filter(|_| field(secret, "access_token").is_some())
        else {
            return Some(RefreshReason::ProactiveExpiry);
        };
        let margin = stamp("issued_at_ms")
            .map(|issued| expires.saturating_sub(issued) / 2)
            .filter(|half| *half > 0)
            .map_or(REFRESH_MARGIN_MS, |half| half.min(REFRESH_MARGIN_MS));
        (expires <= now_ms.saturating_add(margin)).then_some(RefreshReason::ProactiveExpiry)
    }

    /// An API key is static; only a federation credential is renewed.
    fn supports(&self, credential: &CredentialView<'_>) -> bool {
        is_federation(credential)
    }

    fn refresh<'a>(&'a self, context: RefreshContext<'a>) -> UpstreamFuture<'a, CredentialUpdate> {
        Box::pin(async move {
            let settings = Settings::parse(context.credential.secret)?;
            let body = serde_json::to_vec(&settings.exchange_body()?)
                .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))?;
            let mut request = http::Request::builder()
                .method(Method::POST)
                .uri(format!("{}/v1/oauth/token", base_url(context.provider)))
                .body(HttpBody::Bytes(Bytes::from(body)))
                .map_err(|error| UpstreamError::InvalidConfig(error.to_string()))?;
            request.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            request
                .headers_mut()
                .insert(header::ACCEPT, HeaderValue::from_static("application/json"));
            // A transport failure propagates as such: the host keeps the
            // current token and tries again on a later request.
            let WireResponse {
                status,
                body: response,
                ..
            } = context.client.send(request).await?;
            let bytes = crate::channel::read_body(response).await?;
            if !status.is_success() {
                return Err(reject(status, &bytes));
            }
            let token: Value = serde_json::from_slice(&bytes)
                .map_err(|error| UpstreamError::InvalidResponse(error.to_string()))?;
            rotate(context.credential, &settings, &token)
        })
    }
}
