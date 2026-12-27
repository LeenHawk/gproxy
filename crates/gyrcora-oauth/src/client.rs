//! Client authentication and RFC 7591 registration.
use crate::{
    Client, GrantType, Issuer, IssuerError, RegistrationRequest, RegistrationResponse, Result,
    SecretMethod, Store,
    helpers::{basic_credentials, digest, narrow, parse_scopes, required, secret},
};
use subtle::ConstantTimeEq;
use url::Url;

pub(crate) const SECRET_METHODS: [&str; 2] = [
    SecretMethod::ClientSecretBasic.as_str(),
    SecretMethod::ClientSecretPost.as_str(),
];
pub(crate) const AUTH_METHODS: [&str; 3] = ["none", SECRET_METHODS[0], SECRET_METHODS[1]];

/// Limits for one dynamic registration. Defaults permit nothing.
#[derive(Debug, Clone, Default)]
pub struct RegistrationPolicy {
    /// Hosts accepted in redirect URIs. They require HTTPS, except for
    /// `127.0.0.1`, `[::1]` and `localhost`.
    pub redirect_hosts: Vec<String>,
    pub grant_types: Vec<GrantType>,
    pub scopes: Vec<String>,
    /// Assigned to every client registered under this policy.
    pub resources: Vec<String>,
}

impl RegistrationPolicy {
    fn allows_redirect(&self, uri: &str) -> bool {
        let Ok(url) = Url::parse(uri) else {
            return false;
        };
        let Some(host) = url.host_str() else {
            return false;
        };
        let scheme = url.scheme();
        self.redirect_hosts.iter().any(|allowed| allowed == host)
            && (scheme == "https"
                || scheme == "http" && matches!(host, "127.0.0.1" | "[::1]" | "localhost"))
    }
}

impl<S: Store> Issuer<S> {
    /// Accepts HTTP Basic or body credentials. Public clients send only an ID.
    pub(crate) async fn authenticate_client(
        &self,
        authorization: Option<&str>,
        client_id: Option<&str>,
        client_secret: Option<&str>,
    ) -> Result<Client> {
        let failed = || IssuerError::invalid_client("client authentication failed");
        let (id, secret, method) = match authorization {
            Some(header) => {
                if client_secret.is_some() {
                    return Err(IssuerError::invalid_request(
                        "use a single client authentication method",
                    ));
                }
                let (id, secret) = basic_credentials(header).ok_or_else(failed)?;
                if client_id.is_some_and(|value| value != id) {
                    return Err(failed());
                }
                (id, Some(secret), SecretMethod::ClientSecretBasic)
            }
            None => (
                required(client_id, "client_id")?.to_owned(),
                client_secret.map(str::to_owned),
                SecretMethod::ClientSecretPost,
            ),
        };
        let client = self.client(&id).await?;
        let authenticated = match (&client.secret, secret) {
            (None, None) => true,
            (Some(expected), Some(secret)) if method == expected.method => {
                digest(&secret).ct_eq(&expected.digest).into()
            }
            _ => false,
        };
        if !authenticated {
            return Err(failed());
        }
        Ok(client)
    }

    /// Passing a policy is the host's authorization of this registration, for
    /// example after checking an initial access token.
    pub async fn register(
        &self,
        policy: &RegistrationPolicy,
        r: &RegistrationRequest,
        now_ms: i64,
    ) -> Result<RegistrationResponse> {
        let method = match r.token_endpoint_auth_method.as_deref() {
            None | Some("client_secret_basic") => Some(SecretMethod::ClientSecretBasic),
            Some("client_secret_post") => Some(SecretMethod::ClientSecretPost),
            Some("none") => None,
            Some(_) => {
                return Err(IssuerError::invalid_client_metadata(
                    "unsupported token_endpoint_auth_method",
                ));
            }
        };
        let grant_types = if r.grant_types.is_empty() {
            Some(vec![GrantType::AuthorizationCode])
        } else {
            r.grant_types.iter().map(|g| g.parse().ok()).collect()
        }
        .filter(|types| types.iter().all(|g| policy.grant_types.contains(g)))
        .ok_or_else(|| IssuerError::invalid_client_metadata("grant type is not allowed"))?;
        if r.response_types.iter().any(|value| value != "code") {
            return Err(IssuerError::invalid_client_metadata(
                "response_types only supports code",
            ));
        }
        let scopes = narrow(&parse_scopes(&r.scope)?, &policy.scopes)
            .ok_or_else(|| IssuerError::invalid_client_metadata("scope is not allowed"))?;
        let uses_code = grant_types.contains(&GrantType::AuthorizationCode);
        if uses_code && r.redirect_uris.is_empty()
            || !r
                .redirect_uris
                .iter()
                .all(|uri| policy.allows_redirect(uri))
        {
            return Err(IssuerError::invalid_redirect_uri(
                "redirect_uris are missing or not allowed",
            ));
        }
        let id = secret()?;
        let mut client = Client {
            name: r.client_name.clone().unwrap_or_else(|| id.clone()),
            id,
            redirect_uris: r.redirect_uris.clone(),
            grant_types,
            scopes,
            resources: policy.resources.clone(),
            ..Client::default()
        };
        let client_secret = method
            .map(|method| client.issue_secret_with(method))
            .transpose()?;
        client.validate()?;
        self.store.register(client.clone()).await?;
        Ok(RegistrationResponse {
            client_id: client.id,
            client_id_issued_at: now_ms / 1000,
            client_secret_expires_at: client_secret.as_ref().map(|_| 0),
            client_secret,
            client_name: client.name,
            redirect_uris: client.redirect_uris,
            token_endpoint_auth_method: method.map_or("none", SecretMethod::as_str).to_owned(),
            grant_types: client.grant_types,
            response_types: if uses_code {
                vec!["code".into()]
            } else {
                Vec::new()
            },
            scope: client.scopes.join(" "),
        })
    }
}
