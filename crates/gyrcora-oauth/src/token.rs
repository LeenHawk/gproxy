use crate::{
    Actor, Client, Grant, GrantType, IntrospectRequest, IntrospectResponse, Issuer, IssuerError,
    Result, RevokeRequest, Store, TOKEN_TYPE, TokenRequest, TokenResponse,
    helpers::{
        digest, narrow_resources, narrow_scopes, registered_redirect, required, secret,
        verify_challenge,
    },
    store::{Decision, Entry, Kind, Lookup},
};

fn invalid() -> IssuerError {
    IssuerError::invalid_grant("invalid or inactive grant")
}

impl<S: Store> Issuer<S> {
    /// `authorization` is the value of the HTTP Authorization header.
    pub async fn token(
        &self,
        authorization: Option<&str>,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let grant_type: GrantType = required(Some(&r.grant_type), "grant_type")?.parse()?;
        let client = || self.grant_client(authorization, r, grant_type);
        match grant_type {
            GrantType::AuthorizationCode => self.code_token(client().await?, r, now_ms).await,
            GrantType::RefreshToken => self.refresh_token(client().await?, r, now_ms).await,
            GrantType::DeviceCode => self.device_token(client().await?, r, now_ms).await,
            GrantType::TokenExchange => self.exchange_token(client().await?, r, now_ms).await,
            GrantType::ClientCredentials => self.client_token(client().await?, r, now_ms).await,
            // The assertion can stand in for the client ID.
            GrantType::JwtBearer => self.workload_token(authorization, r, now_ms).await,
        }
    }

    async fn grant_client(
        &self,
        authorization: Option<&str>,
        r: &TokenRequest,
        grant_type: GrantType,
    ) -> Result<Client> {
        let client = self
            .authenticate_client(
                authorization,
                r.client_id.as_deref(),
                r.client_secret.as_deref(),
            )
            .await?;
        client.check_grant(grant_type)?;
        Ok(client)
    }

    async fn find_secret(&self, value: &str) -> Result<Entry> {
        self.store
            .find(Lookup::Digest(digest(value)))
            .await?
            .ok_or_else(invalid)
    }

    async fn code_token(
        &self,
        client: Client,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let source = self
            .find_secret(required(r.code.as_deref(), "code")?)
            .await?;
        let Kind::Code {
            grant,
            redirect_uri,
            challenge,
        } = &source.kind
        else {
            return Err(invalid());
        };
        let uri = required(r.redirect_uri.as_deref(), "redirect_uri")?;
        if uri != redirect_uri {
            return Err(invalid());
        }
        registered_redirect(&client.redirect_uris, uri)?;
        verify_challenge(
            required(r.code_verifier.as_deref(), "code_verifier")?,
            challenge,
        )?;
        self.redeem(&client, r, &source, grant, now_ms).await
    }

    async fn refresh_token(
        &self,
        client: Client,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let source = self
            .find_secret(required(r.refresh_token.as_deref(), "refresh_token")?)
            .await?;
        let Kind::Refresh(grant) = &source.kind else {
            return Err(invalid());
        };
        self.redeem(&client, r, &source, grant, now_ms).await
    }

    async fn device_token(
        &self,
        client: Client,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let hash = digest(required(r.device_code.as_deref(), "device_code")?);
        let source = self
            .store
            .poll_device(hash, &client.id, now_ms)
            .await?
            .ok_or_else(invalid)?;
        let Kind::Device(device) = &source.kind else {
            return Err(invalid());
        };
        // A repeated poll must not revoke the issued tokens.
        if device.client_id != client.id || source.consumed {
            return Err(invalid());
        }
        if source.expires_at_ms <= now_ms {
            return Err(IssuerError::expired_token("device code expired"));
        }
        match &device.decision {
            Decision::Pending => Err(IssuerError::authorization_pending("awaiting approval")),
            Decision::Denied => Err(IssuerError::access_denied("device authorization denied")),
            Decision::Approved(grant) => self.redeem(&client, r, &source, grant, now_ms).await,
        }
    }

    /// Consume a code, refresh token or approved device code. Reuse revokes the grant.
    async fn redeem(
        &self,
        client: &Client,
        r: &TokenRequest,
        source: &Entry,
        grant: &Grant,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        if grant.client_id != client.id {
            return Err(invalid());
        }
        if source.consumed {
            self.store.revoke(&grant.id).await?;
            return Err(invalid());
        }
        if source.expires_at_ms <= now_ms {
            return Err(invalid());
        }
        self.allow_grant(grant).await?;
        let mut grant = grant.clone();
        let nonce = grant.nonce.take();
        // Only the access token is narrowed; the refresh token keeps the full grant.
        let mut access_grant = grant.clone();
        access_grant.resources = narrow_resources(&r.resource, &grant.resources)?;
        if matches!(source.kind, Kind::Refresh(_)) {
            access_grant.scopes = narrow_scopes(&r.scope, &grant.scopes)?;
        }
        let id_token = self.id_token(&access_grant, nonce, now_ms)?;
        let (access, mut response) = self.access_token(access_grant, now_ms)?;
        response.id_token = id_token;
        let refresh = if client.grant_types.contains(&GrantType::RefreshToken) {
            let token = secret()?;
            let kind = Kind::Refresh(grant);
            let entry = Entry::new(&token, kind, now_ms, self.lifetimes.refresh_secs);
            response.refresh_token = Some(token);
            Some(entry)
        } else {
            None
        };
        if !self.store.exchange(source, access, refresh, now_ms).await? {
            return Err(invalid());
        }
        Ok(response)
    }

    async fn client_token(
        &self,
        client: Client,
        r: &TokenRequest,
        now_ms: i64,
    ) -> Result<TokenResponse> {
        let grant = Grant {
            id: secret()?,
            user_id: None,
            scopes: narrow_scopes(&r.scope, &client.scopes)?,
            resources: narrow_resources(&r.resource, &client.resources)?,
            client_id: client.id,
            nonce: None,
            auth_time: None,
            actor: None,
        };
        self.allow_grant(&grant).await?;
        let (access, response) = self.access_token(grant, now_ms)?;
        self.store.insert(access).await?;
        Ok(response)
    }

    pub(crate) async fn allow_grant(&self, grant: &Grant) -> Result<()> {
        self.allow(
            grant.user_id.as_deref(),
            &grant.client_id,
            &grant.scopes,
            &grant.resources,
        )
        .await
    }

    pub(crate) fn access_token(&self, grant: Grant, now_ms: i64) -> Result<(Entry, TokenResponse)> {
        let access_token = secret()?;
        let ttl = self.lifetimes.access_secs;
        let scope = grant.scopes.join(" ");
        let entry = Entry::new(&access_token, Kind::Access(grant), now_ms, ttl);
        let response = TokenResponse {
            access_token,
            refresh_token: None,
            id_token: None,
            issued_token_type: None,
            token_type: TOKEN_TYPE.into(),
            expires_in: ttl.into(),
            scope,
        };
        Ok((entry, response))
    }

    /// Verify an opaque bearer and resolve the current subject and grant. Name
    /// the resource being accessed, or None for an API without a resource URI.
    /// A token bound to resources is only valid for those, and an unbound
    /// token is not valid for a named resource.
    pub async fn authenticate(
        &self,
        token: &str,
        resource: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<Grant>> {
        let access = self.store.resolve_access(digest(token), now_ms).await?;
        Ok(access
            .map(|access| access.grant)
            .filter(|grant| match resource {
                Some(resource) => grant.resources.iter().any(|r| r == resource),
                None => grant.resources.is_empty(),
            }))
    }

    /// RFC 7662 for access tokens. Refresh tokens and tokens meant for other
    /// resource servers are reported as inactive.
    pub async fn introspect(
        &self,
        authorization: Option<&str>,
        r: &IntrospectRequest,
        now_ms: i64,
    ) -> Result<IntrospectResponse> {
        let caller = self
            .authenticate_client(
                authorization,
                r.client_id.as_deref(),
                r.client_secret.as_deref(),
            )
            .await?;
        let served = caller.introspection.ok_or_else(|| {
            IssuerError::unauthorized_client("introspection is not allowed for this client")
        })?;
        let token = required(Some(&r.token), "token")?;
        let Some(access) = self.store.resolve_access(digest(token), now_ms).await? else {
            return Ok(IntrospectResponse::default());
        };
        let grant = access.grant;
        let unbound = grant.resources.is_empty();
        let aud: Vec<_> = grant
            .resources
            .into_iter()
            .filter(|resource| served.contains(resource))
            .collect();
        if aud.is_empty() && !(unbound && served.is_empty()) {
            return Ok(IntrospectResponse::default());
        }
        Ok(IntrospectResponse {
            active: true,
            iss: Some(self.base.clone()),
            sub: grant.user_id,
            client_id: Some(grant.client_id),
            act: grant.actor.map(|sub| Actor { sub }),
            scope: Some(grant.scopes.join(" ")),
            aud,
            token_type: Some(TOKEN_TYPE.into()),
            exp: Some(access.expires_at_ms / 1000),
        })
    }

    /// RFC 7009 returns the same success for unknown and already revoked tokens.
    /// Public clients may omit their ID.
    pub async fn revoke(&self, authorization: Option<&str>, r: &RevokeRequest) -> Result<()> {
        let token = required(Some(&r.token), "token")?;
        let client_id = r.client_id.as_deref();
        let secret = r.client_secret.as_deref();
        let caller = if authorization.is_some() || client_id.is_some() || secret.is_some() {
            Some(
                self.authenticate_client(authorization, client_id, secret)
                    .await?,
            )
        } else {
            None
        };
        if let Some(Entry {
            kind: Kind::Access(grant) | Kind::Refresh(grant),
            ..
        }) = self.store.find(Lookup::Digest(digest(token))).await?
        {
            let caller = match caller {
                Some(client) => client,
                None => {
                    self.authenticate_client(None, Some(&grant.client_id), None)
                        .await?
                }
            };
            if caller.id == grant.client_id {
                self.store.revoke(&grant.id).await?;
            }
        }
        Ok(())
    }
}
