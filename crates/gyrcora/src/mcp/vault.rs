//! What a credential adds to requests. It stays bound to the origin it was
//! entered for, so a changed address never receives it.
use super::{Failure, Mcp, Served, Server, failure};
use crate::{
    channel::builtin::{Account, Material},
    config::McpServer,
    standard::now_ms,
};
use gyrcora_mcp::oauth::{OAuthError, Token};
use http::{HeaderMap, HeaderName, HeaderValue, header};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const KIND: &str = "mcp";
const RENEW_BEFORE_MS: i64 = 300_000;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Secret {
    pub origin: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Sent as a bearer token.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub token: Option<Token>,
}

impl Secret {
    pub fn seal(&self) -> Option<Material> {
        let lifetime = self.token.as_ref().and_then(|token| token.expires_in_secs);
        Some(Material {
            auth_kind: KIND.into(),
            secret: serde_json::to_value(self).ok()?,
            metadata: Default::default(),
            expires_at_ms: lifetime.map(|secs| now().saturating_add(secs.saturating_mul(1000))),
        })
    }

    pub fn of(account: &Account) -> Option<Self> {
        let material = &account.material;
        if material.auth_kind != KIND {
            return None;
        }
        serde_json::from_value(material.secret.clone()).ok()
    }

    pub fn request_headers(&self) -> Option<HeaderMap> {
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
            headers.insert(name, sensitive(value)?);
        }
        let token = self.token.as_ref().map(|token| &token.access_token);
        if let Some(bearer) = token.or(self.key.as_ref()) {
            let value = sensitive(&format!("Bearer {bearer}"))?;
            headers.insert(header::AUTHORIZATION, value);
        }
        Some(headers)
    }
}

fn sensitive(value: &str) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(value).ok()?;
    value.set_sensitive(true);
    Some(value)
}

fn now() -> i64 {
    now_ms() as i64
}

pub(super) fn origin(url: &url::Url) -> String {
    url.origin().ascii_serialization()
}

impl Mcp {
    /// The headers and the version of a credential. A due one, or the version
    /// that the server refused, is renewed first.
    pub(super) async fn headers(
        &self,
        server: &Server<'_>,
        id: &str,
        refused: Option<i64>,
    ) -> Served<(HeaderMap, i64)> {
        let config = server.config;
        let (mut account, mut secret) = self.secret(config, id).await?;
        let due = |account: &Account, secret: &Secret| match refused {
            Some(version) => version == account.version,
            None => {
                secret.token.as_ref().is_some_and(Token::renewable)
                    && account
                        .material
                        .expires_at_ms
                        .is_some_and(|at| at <= now().saturating_add(RENEW_BEFORE_MS))
            }
        };
        if due(&account, &secret) {
            let credentials = self.credentials.clone();
            let client = server.client.clone();
            let (owned, version) = (id.to_owned(), account.version);
            // A dropped request must not lose a rotated refresh token.
            let renewal = tokio::spawn(async move {
                let _guard = credentials.exclusive(&owned).await;
                let account = credentials.account(&owned).await.map_err(|_| None)?;
                if account.version != version {
                    return Ok(());
                }
                let mut secret = Secret::of(&account).ok_or(None)?;
                let token = secret.token.take().filter(Token::renewable).ok_or(None)?;
                let next = match token.renew(&*client).await {
                    Ok(next) => next,
                    Err(OAuthError::Rejected(reason)) => {
                        let store = credentials.store();
                        let _ = store.invalidate_credential(&owned, version, &reason).await;
                        return Err(Some(reason));
                    }
                    Err(error) => return Err(Some(error.to_string())),
                };
                secret.token = Some(next);
                let material = secret.seal().ok_or(None)?;
                let saved = credentials.save(&account, &material).await;
                saved.map(drop).map_err(|_| None)
            });
            let renewed = renewal.await.unwrap_or(Err(None));
            if let Err(reason) = &renewed {
                let reason = reason.as_deref().unwrap_or("not renewable");
                tracing::warn!(credential = %id, reason, "MCP credential not renewed");
            }
            let valid = account.material.expires_at_ms.is_none_or(|at| at > now());
            if renewed.is_err() && (refused.is_some() || !valid) {
                return Err(failure(
                    config,
                    "the server refused the gateway's credential, an administrator has to replace it",
                ));
            }
            (account, secret) = self.secret(config, id).await?;
        }
        let headers = secret
            .request_headers()
            .ok_or_else(|| failure(config, "invalid credential"))?;
        Ok((headers, account.version))
    }

    async fn secret(&self, server: &McpServer, id: &str) -> Result<(Account, Secret), Failure> {
        let account = self
            .credentials
            .account(id)
            .await
            .map_err(|_| failure(server, "the credential cannot be read"))?;
        let secret =
            Secret::of(&account).ok_or_else(|| failure(server, "not a credential for MCP"))?;
        let url = crate::config::server_url(&server.url).map_err(|e| failure(server, e))?;
        if secret.origin != origin(&url) {
            return Err(failure(
                server,
                "the credential was entered for another address",
            ));
        }
        Ok((account, secret))
    }
}
