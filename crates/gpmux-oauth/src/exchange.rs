//! RFC 8693 exchange of a local access token or a trusted workload JWT.
use crate::{
    Client, Issuer, IssuerError, IssuerErrorCode, Result, Store, TokenRequest, TokenResponse,
    helpers::{digest, narrow_resources, narrow_scopes, required},
    oidc::OPENID,
};

pub const JWT_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:jwt";
pub const ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";

impl<S: Store> Issuer<S> {
    pub(crate) async fn exchange_token(
        &self,
        client: Client,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        if client.secret.is_none() {
            return Err(IssuerError::unauthorized_client(
                "token exchange needs a client secret",
            ));
        }
        let subject_token = required(r.subject_token.as_deref(), "subject_token")?;
        let subject_type = required(r.subject_token_type.as_deref(), "subject_token_type")?;
        let requested_type = r.requested_token_type.as_deref();
        if requested_type.is_some_and(|value| value != ACCESS_TOKEN_TYPE) {
            return Err(IssuerError::invalid_request(
                "only access tokens can be issued",
            ));
        }
        if r.actor_token.is_some() || r.actor_token_type.is_some() {
            return Err(IssuerError::invalid_request("actor_token is not supported"));
        }
        if r.audience.is_some() {
            return Err(IssuerError::invalid_target(
                "audience is not supported, use resource",
            ));
        }

        match subject_type {
            ACCESS_TOKEN_TYPE => {}
            JWT_TOKEN_TYPE => {
                return self
                    .exchange_workload(client, r, subject_token, now_ms)
                    .await
                    .map_err(|mut e| {
                        if e.code == IssuerErrorCode::InvalidGrant {
                            e.code = IssuerErrorCode::InvalidRequest;
                            e.description = "subject_token rejected".into();
                        }
                        e
                    });
            }
            _ => {
                return Err(IssuerError::invalid_request(
                    "unsupported subject_token_type",
                ));
            }
        }

        // RFC 8693 section 2.2.2 requires invalid_request for a bad subject token.
        let rejected = || IssuerError::invalid_request("subject_token rejected");
        let subject = digest(subject_token);
        let access = self
            .store
            .resolve_access(subject, now_ms)
            .await?
            .ok_or_else(rejected)?;
        let mut grant = access.grant;
        let own = grant.client_id == client.id;
        if !own && !client.serves(&grant.resources) {
            return Err(rejected());
        }

        // Sign-in stays with the original client.
        let had_scopes = !grant.scopes.is_empty();
        grant.scopes.retain(|scope| scope != OPENID);
        if had_scopes && grant.scopes.is_empty() {
            return Err(IssuerError::invalid_scope("no scope can be exchanged"));
        }
        grant.scopes = narrow_scopes(&r.scope, &grant.scopes)?;
        grant.resources = narrow_resources(&r.resource, &grant.resources)?;
        self.allow_grant(&grant).await?;
        if !own {
            self.allow(
                grant.user_id.as_deref(),
                &client.id,
                &grant.scopes,
                &grant.resources,
            )
            .await?;
            grant.actor = Some(client.id);
        }

        // The grant ID is kept, so revoking the grant covers the new token.
        grant.auth_time = None;
        let (mut entry, mut response) = self.access_token(grant, now_ms)?;
        entry.expires_at_ms = entry.expires_at_ms.min(access.expires_at_ms);
        response.expires_in = (entry.expires_at_ms - now_ms) / 1000;
        response.issued_token_type = Some(ACCESS_TOKEN_TYPE.into());
        if !self.store.derive_access(subject, entry, now_ms).await? {
            return Err(rejected());
        }
        Ok(response)
    }
}

impl Client {
    /// Whether tokens with these resources are meant for this resource server.
    fn serves(&self, resources: &[String]) -> bool {
        self.introspection.as_ref().is_some_and(|served| {
            if resources.is_empty() {
                served.is_empty()
            } else {
                resources.iter().any(|resource| served.contains(resource))
            }
        })
    }
}
