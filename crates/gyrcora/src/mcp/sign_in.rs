//! Credentials as the operator manages them. Secrets go in and never out.
use super::{
    Failure, Mcp,
    vault::{Secret, origin},
};
use crate::{
    client::Client,
    config::{McpServer, server_url},
    management::ManagementError,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gyrcora_mcp::oauth::{OAuthError, Proof, SignIn, Token};
use http::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

const PENDING_TTL: Duration = Duration::from_secs(900);
const MAX_PENDING: usize = 256;

struct Waiting {
    user: String,
    origin: String,
    client: Arc<Client>,
    expiry: Instant,
    sign_in: SignIn,
}

#[derive(Default)]
pub(super) struct Pending(Mutex<HashMap<String, Waiting>>);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "McpCredentialKind"))]
pub enum CredentialKind {
    None,
    Key,
    SignIn,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "McpStoredCredential"))]
pub struct StoredCredential {
    pub id: String,
    pub kind: CredentialKind,
    /// The names of additional headers.
    pub headers: Vec<String>,
    /// Set for a sign-in that cannot be renewed.
    pub expires_at_ms: Option<i64>,
    /// Why the server stopped accepting it for good.
    pub invalid: Option<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "McpSignInStarted"))]
pub struct SignInStarted {
    pub session: String,
    pub authorize_url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SaveMcpCredential", optional_fields = nullable))]
pub struct SaveCredential {
    /// The only origin that will receive the credential.
    pub url: String,
    /// Replaces this credential instead of creating one.
    pub id: Option<String>,
    /// Sent as a bearer token.
    pub key: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

fn invalid(field: &str, reason: impl ToString) -> ManagementError {
    ManagementError::InvalidField {
        field: field.into(),
        reason: reason.to_string(),
    }
}

pub(super) fn random() -> Result<String, ManagementError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| ManagementError::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Mcp {
    async fn store(&self, id: Option<String>, secret: Secret) -> Result<String, ManagementError> {
        let material = secret.seal().ok_or(ManagementError::Unavailable)?;
        let text = serde_json::to_string(&material).map_err(|_| ManagementError::Unavailable)?;
        let Some(id) = id else {
            let id = format!("mcp-{}", &random()?[..16]);
            self.credentials
                .put(&id, &text, None)
                .await
                .map_err(|_| ManagementError::Unavailable)?;
            return Ok(id);
        };
        let _guard = self.credentials.exclusive(&id).await;
        let account = self.credentials.account(&id).await;
        let account = account.map_err(|_| ManagementError::NotFound)?;
        if Secret::of(&account).is_none() {
            return Err(ManagementError::NotFound);
        }
        self.credentials
            .save(&account, &material)
            .await
            .map_err(|_| ManagementError::Unavailable)?;
        Ok(id)
    }

    pub async fn save(&self, request: SaveCredential) -> Result<String, ManagementError> {
        let url = server_url(&request.url).map_err(|e| invalid("url", e))?;
        if request.headers.iter().any(|(name, value)| {
            HeaderName::from_bytes(name.as_bytes()).is_err()
                || HeaderValue::from_str(value).is_err()
        }) {
            return Err(invalid("headers", "invalid header name or value"));
        }
        let secret = Secret {
            origin: origin(&url),
            headers: request.headers,
            key: request.key.filter(|key| !key.trim().is_empty()),
            token: None,
        };
        if secret.request_headers().is_none() {
            return Err(invalid("key", "cannot be sent as a header"));
        }
        self.store(request.id, secret).await
    }

    /// Facts about those of `ids` that are stored MCP credentials.
    pub async fn stored(&self, ids: &[String]) -> Result<Vec<StoredCredential>, ManagementError> {
        let names: Vec<&str> = ids.iter().map(String::as_str).collect();
        let supply = self.manager.store().supply(&names).await?;
        let mut found = Vec::new();
        for id in ids {
            let Ok(account) = self.credentials.account(id).await else {
                continue;
            };
            let Some(secret) = Secret::of(&account) else {
                continue;
            };
            let state = supply.credentials.get(id);
            let renewable = secret.token.as_ref().is_some_and(Token::renewable);
            found.push(StoredCredential {
                id: id.clone(),
                kind: match (&secret.token, &secret.key) {
                    (Some(_), _) => CredentialKind::SignIn,
                    (None, Some(_)) => CredentialKind::Key,
                    _ => CredentialKind::None,
                },
                headers: secret.headers.into_keys().collect(),
                expires_at_ms: account.material.expires_at_ms.filter(|_| !renewable),
                invalid: state.and_then(|state| state.invalid.clone()),
            });
        }
        Ok(found)
    }

    pub async fn start_sign_in(
        &self,
        user: &str,
        server: &McpServer,
    ) -> Result<SignInStarted, ManagementError> {
        let url = server_url(&server.url).map_err(|e| invalid("url", e))?;
        let client = Self::client(&self.manager.snapshot(), server).await;
        let client = client.map_err(|Failure(reason)| invalid("network", reason))?;
        let verifier = random()?;
        let proof = Proof {
            state: random()?,
            challenge: URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            verifier,
        };
        let start = SignIn::start(&*client, &server.url, proof);
        let sign_in = within(start).await.map_err(|e| invalid("url", e))?;
        let started = SignInStarted {
            session: random()?,
            authorize_url: sign_in.authorize_url.clone(),
        };
        let now = Instant::now();
        let mut pending = self
            .sign_ins
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        pending.retain(|_, waiting| waiting.expiry > now);
        if pending.len() >= MAX_PENDING {
            return Err(ManagementError::Unavailable);
        }
        pending.insert(
            started.session.clone(),
            Waiting {
                user: user.to_owned(),
                origin: origin(&url),
                client,
                expiry: now + PENDING_TTL,
                sign_in,
            },
        );
        Ok(started)
    }

    /// `address` is the one on which the browser ended. `replace` names the
    /// credential to renew.
    pub async fn finish_sign_in(
        &self,
        user: &str,
        session: &str,
        address: &str,
        replace: Option<String>,
    ) -> Result<String, ManagementError> {
        let (waiting, code) = {
            let mut pending = self
                .sign_ins
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let waiting = pending
                .get(session)
                .filter(|waiting| waiting.user == user && waiting.expiry > Instant::now())
                .ok_or(ManagementError::NotFound)?;
            let code = waiting.sign_in.code(address);
            let code = code.map_err(|e| invalid("address", e))?;
            let waiting = pending.remove(session).ok_or(ManagementError::NotFound)?;
            (waiting, code)
        };
        let finish = waiting.sign_in.finish(&*waiting.client, &code);
        let token = within(finish).await.map_err(|e| invalid("address", e))?;
        let mut secret = Secret {
            origin: waiting.origin,
            token: Some(token),
            ..Default::default()
        };
        // A new sign-in keeps the additional headers of the same server.
        if let Some(id) = &replace
            && let Ok(account) = self.credentials.account(id).await
            && let Some(old) = Secret::of(&account)
            && old.origin == secret.origin
        {
            secret.headers = old.headers;
        }
        self.store(replace, secret).await
    }
}

async fn within<T>(work: impl Future<Output = Result<T, OAuthError>>) -> Result<T, OAuthError> {
    tokio::time::timeout(Duration::from_secs(30), work)
        .await
        .unwrap_or(Err(OAuthError::Invalid("no answer in time")))
}

/// A credential in the form of the store, for the import from v4.
pub fn sealed(
    url: &str,
    headers: BTreeMap<String, String>,
    key: Option<String>,
    token: Option<Token>,
    expires_at_ms: Option<i64>,
) -> Option<String> {
    let secret = Secret {
        origin: origin(&server_url(url).ok()?),
        headers,
        key,
        token,
    };
    secret.request_headers()?;
    let mut material = secret.seal()?;
    material.expires_at_ms = expires_at_ms;
    serde_json::to_string(&material).ok()
}
