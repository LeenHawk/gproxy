//! RFC 8628. Approval binds the pending request to a subject; only the
//! holder of the original high-entropy device code can redeem that grant.
use crate::{
    ConsentDecision, DeviceCodeRequest, DeviceCodeResponse, DeviceDecided, DeviceDetails, Grant,
    GrantType, Issuer, IssuerError, Result, Store,
    helpers::{
        digest, group_user_code, mint_user_code, narrow_resources, normalize_user_code, secret,
    },
    store::{self, Decision, Device, Entry, Kind, Lookup},
};

impl<S: Store> Issuer<S> {
    pub async fn device_code(
        &self,
        authorization: Option<&str>,
        request: &DeviceCodeRequest,
        now_ms: i64,
    ) -> Result<DeviceCodeResponse> {
        let client = self
            .authenticate_client(
                authorization,
                request.client_id.as_deref(),
                request.client_secret.as_deref(),
            )
            .await?;
        client.check_grant(GrantType::DeviceCode)?;
        let scopes = self.requested_scopes(&client, &request.scope)?;
        let resources = narrow_resources(&request.resource, &client.resources)?;
        let device_code = secret()?;
        let user_code = mint_user_code()?;
        let grouped = group_user_code(&user_code);
        let device = Device {
            user_code,
            client_id: client.id,
            scopes,
            resources,
            decision: Decision::Pending,
            polling: store::Polling::new(now_ms),
        };
        let ttl = self.lifetimes.device_secs;
        self.store
            .insert(Entry::new(&device_code, Kind::Device(device), now_ms, ttl))
            .await?;
        Ok(DeviceCodeResponse {
            device_code,
            user_code: grouped.clone(),
            verification_uri: self.verification_uri.clone(),
            verification_uri_complete: format!("{}?user_code={grouped}", self.verification_uri),
            expires_in: ttl.into(),
            interval: store::DEVICE_INTERVAL_SECS,
        })
    }

    async fn pending(
        &self,
        user_code: &str,
        now_ms: i64,
    ) -> Result<(store::Digest, DeviceDetails)> {
        let code = normalize_user_code(user_code);
        let Some(Entry {
            digest,
            expires_at_ms,
            kind: Kind::Device(device),
            ..
        }) = self.store.find(Lookup::UserCode(&code)).await?
        else {
            return Err(no_device());
        };
        if expires_at_ms <= now_ms || device.decision != Decision::Pending {
            return Err(no_device());
        }
        let client = self.client(&device.client_id).await?;
        Ok((
            digest,
            DeviceDetails {
                client_id: client.id,
                client_name: client.name,
                user_code: device.user_code,
                scopes: device.scopes,
                resources: device.resources,
                expires_at_ms,
            },
        ))
    }

    pub async fn device_details(&self, user_code: &str, now_ms: i64) -> Result<DeviceDetails> {
        self.pending(user_code, now_ms)
            .await
            .map(|(_, details)| details)
    }

    pub async fn device_decision(
        &self,
        user: &str,
        user_code: &str,
        decision: ConsentDecision,
        now_ms: i64,
    ) -> Result<DeviceDecided> {
        let (hash, d) = self.pending(user_code, now_ms).await?;
        self.allow(Some(user), &d.client_id, &d.scopes, &d.resources)
            .await?;
        let approved = decision == ConsentDecision::Approve;
        let decision = if approved {
            Decision::Approved(Grant {
                id: secret()?,
                user_id: Some(user.into()),
                client_id: d.client_id,
                scopes: d.scopes,
                resources: d.resources,
                nonce: None,
                auth_time: None,
                actor: None,
            })
        } else {
            Decision::Denied
        };
        if !self.store.decide(hash, decision, now_ms).await? {
            return Err(no_device());
        }
        Ok(DeviceDecided {
            user_code: group_user_code(&d.user_code),
            approved,
        })
    }

    pub async fn device_cancel(
        &self,
        client_id: &str,
        device_code: &str,
        now_ms: i64,
    ) -> Result<()> {
        self.client(client_id).await?;
        let hash = digest(device_code);
        if let Some(Entry {
            kind: Kind::Device(d),
            ..
        }) = self.store.find(Lookup::Digest(hash)).await?
            && d.client_id == client_id
        {
            self.store.decide(hash, Decision::Denied, now_ms).await?;
        }
        Ok(())
    }
}

fn no_device() -> IssuerError {
    IssuerError::invalid_grant("no pending device authorization for that code")
}
