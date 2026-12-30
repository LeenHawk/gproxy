//! Upstream credentials that belong to the selected account. They go to the
//! providers of the platform, and only requests of the account use them.
use super::{Action, ManagementError, Resource, Result, Session, allow, invalid};
use crate::{
    config::{Document, Provider, conflict},
    engine::routing::Credential,
    standard::Channels,
};
use serde::Serialize;

pub use crate::engine::routing::Owner;

/// Another publication can come first this many times.
const ATTEMPTS: usize = 5;

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct OwnProvider {
    pub id: String,
    pub name: String,
    pub channel: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct OwnCredential {
    pub id: String,
    pub label: Option<String>,
    pub provider: OwnProvider,
    pub enabled: bool,
    /// Why the vendor refuses it for good.
    pub invalid: Option<String>,
}

fn summary(provider: &Provider) -> OwnProvider {
    OwnProvider {
        id: provider.id.clone(),
        name: provider.name.clone(),
        channel: provider.channel.clone(),
    }
}

fn detach(document: &mut Document, removed: impl Fn(&Credential) -> bool) -> Vec<String> {
    let mut ids = Vec::new();
    for provider in &mut document.providers {
        provider.credentials.retain(|credential| {
            let removed = removed(credential);
            if removed {
                ids.push(credential.id.clone());
            }
            !removed
        });
    }
    let accounting = &mut document.accounting;
    let rules = &mut accounting.rules;
    for id in &ids {
        accounting.credentials.remove(id);
        rules.visibility.credentials.remove(id);
    }
    let conditions = (rules.permissions.iter_mut().map(|rule| &mut rule.when))
        .chain(rules.rewrites.iter_mut().map(|rule| &mut rule.when))
        .chain(rules.prices.iter_mut().map(|rule| &mut rule.when))
        .chain(rules.limits.iter_mut().map(|rule| &mut rule.when));
    for named in conditions.filter_map(|when| when.credentials.as_mut()) {
        named.retain(|id| !ids.contains(id));
    }
    ids
}

impl Session {
    /// Those of an organization belong to it, not to the administrator who
    /// adds them.
    pub fn credential_owner(&self, id: Option<&str>) -> Result<Owner> {
        let organization = self.organization_id();
        let resource = Resource {
            id,
            organization,
            user: Some(self.user_id()),
        };
        allow(&self.policy_caller()?, Action::ManageCredentials, resource)?;
        Ok(match organization {
            Some(id) => {
                self.require_admin()?;
                Owner::Organization(id.to_owned())
            }
            None => Owner::User(self.user_id().to_owned()),
        })
    }

    pub async fn own_credentials(&self) -> Result<Vec<OwnCredential>> {
        let owner = Some(self.credential_owner(None)?);
        let (manager, snapshot) = self.managed()?;
        let providers = snapshot.document.providers.iter();
        let found: Vec<_> = providers
            .flat_map(|provider| provider.credentials.iter().map(move |c| (provider, c)))
            .filter(|(_, credential)| credential.owner == owner)
            .collect();
        let ids: Vec<_> = found.iter().map(|(_, c)| c.id.as_str()).collect();
        let supply = manager.store().supply(&ids).await?;
        let views = found.into_iter().map(|(provider, credential)| {
            let id = &credential.id;
            let state = supply.credentials.get(id);
            OwnCredential {
                id: id.clone(),
                label: credential.label.clone(),
                provider: summary(provider),
                enabled: !snapshot.accounting.credential_policy(id).disabled,
                invalid: state.and_then(|state| state.invalid.clone()),
            }
        });
        Ok(views.collect())
    }

    /// The providers that take credentials of the account.
    pub fn credential_providers(&self) -> Result<Vec<OwnProvider>> {
        self.credential_owner(None)?;
        let (_, snapshot) = self.managed()?;
        let caller = self.policy_caller()?;
        let providers = snapshot.document.providers.iter();
        let open = providers
            .filter(|p| p.enabled && p.profile.is_some() && caller.can_use_provider(&p.id));
        Ok(open.map(summary).collect())
    }

    /// The connection of a provider that takes credentials of the account.
    pub fn credential_profile(&self, provider: &str) -> Result<(&str, &str)> {
        let open = self.credential_providers()?;
        if !open.iter().any(|item| item.id == provider) {
            return Err(ManagementError::NotFound);
        }
        let (_, snapshot) = self.managed()?;
        let mut providers = snapshot.document.providers.iter();
        providers
            .find(|item| item.id == provider)
            .and_then(|item| Some((item.profile.as_deref()?, item.channel.as_str())))
            .ok_or(ManagementError::NotFound)
    }

    /// Publish a stored credential as one of the account.
    pub async fn adopt_credential(
        &self,
        channels: &Channels,
        provider: &str,
        id: &str,
        label: Option<String>,
    ) -> Result<()> {
        let owner = self.credential_owner(Some(id))?;
        let (manager, _) = self.managed()?;
        for _ in 0..ATTEMPTS {
            let snapshot = manager.snapshot();
            let mut document = snapshot.document.clone();
            let mut providers = document.providers.iter_mut();
            let entry = providers
                .find(|item| item.id == provider)
                .ok_or(ManagementError::NotFound)?;
            let profile = entry.profile.as_deref().ok_or(ManagementError::NotFound)?;
            entry.profile = Some(channels.admit(profile, id).await?);
            entry.credentials.push(Credential {
                id: id.to_owned(),
                label: label.clone(),
                owner: Some(owner.clone()),
                weight: None,
                slots: None,
                network: None,
            });
            match manager.publish(snapshot.revision, document).await {
                Err(ManagementError::Conflict { .. }) => manager.refresh().await?,
                result => return result.map(drop),
            };
        }
        Err(conflict())
    }

    pub async fn enable_own_credential(&self, id: &str, enabled: bool) -> Result<()> {
        self.edit_own(id, |document| {
            let policies = &mut document.accounting.credentials;
            policies.entry(id.to_owned()).or_default().disabled = !enabled;
        })
        .await
    }

    /// Publishing also erases the secret.
    pub async fn remove_own_credential(&self, id: &str) -> Result<()> {
        self.edit_own(id, |document| {
            detach(document, |credential| credential.id == id);
        })
        .await
    }

    async fn edit_own(&self, id: &str, change: impl FnOnce(&mut Document)) -> Result<()> {
        let owner = Some(self.credential_owner(Some(id))?);
        let (manager, snapshot) = self.managed()?;
        let mut document = snapshot.document.clone();
        let mut credentials = document.providers.iter().flat_map(|p| &p.credentials);
        if !credentials.any(|credential| credential.id == id && credential.owner == owner) {
            return Err(ManagementError::NotFound);
        }
        change(&mut document);
        manager.publish(snapshot.revision, document).await.map(drop)
    }

    /// Remove what a deleted account leaves behind. Another one can get its ID.
    pub async fn release_credentials(&self, owner: &Owner) -> Result<()> {
        let Ok((manager, _)) = self.managed() else {
            return Ok(());
        };
        for _ in 0..ATTEMPTS {
            let snapshot = manager.snapshot();
            let mut document = snapshot.document.clone();
            if detach(&mut document, |c| c.owner.as_ref() == Some(owner)).is_empty() {
                return Ok(());
            }
            match manager.publish(snapshot.revision, document).await {
                Err(ManagementError::Conflict { .. }) => manager.refresh().await?,
                result => return result.map(drop),
            };
        }
        Err(conflict())
    }
}

/// Without surrounding spaces. None if nothing is left.
pub fn credential_label(label: Option<String>) -> Result<Option<String>> {
    let label = label.map(|label| label.trim().to_owned());
    let label = label.filter(|label| !label.is_empty());
    if label
        .as_ref()
        .is_some_and(|label| label.chars().count() > 128)
    {
        return Err(invalid("label", "at most 128 characters"));
    }
    Ok(label)
}
