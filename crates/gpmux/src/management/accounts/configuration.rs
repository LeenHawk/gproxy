//! Configuration management is available only to authenticated interactive
//! sessions. Organization editors use a separate, scoped representation.
use super::{Action, ManagementError, Page, Resource, Result, Session, allow, invalid};
use crate::{
    config::{
        Document, Manager, Preview, Snapshot, Status,
        organization::{self, OrganizationRules},
    },
    management::{ListProviders, Management, Provider},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Versioned<T> {
    pub revision: i64,
    pub value: T,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Publish<T> {
    pub expected_revision: i64,
    pub value: T,
}

impl Session {
    fn managed(&self) -> Result<(&Manager, &Snapshot)> {
        let (manager, snapshot) = self.managed.as_ref().ok_or(ManagementError::Unavailable)?;
        Ok((manager, snapshot))
    }

    fn platform(&self, write: bool) -> Result<(&Manager, &Snapshot)> {
        if self.organization_id().is_some() {
            return Err(ManagementError::Forbidden);
        }
        let caller = self.policy_caller()?;
        let resource = Resource::default();
        if write || caller.manage(Action::ViewConfiguration, &resource).is_err() {
            allow(&caller, Action::ManageConfiguration, resource)?;
        }
        self.managed()
    }

    pub async fn configuration_status(&self) -> Result<Status> {
        self.platform(false)?.0.status().await
    }

    pub fn configuration(&self) -> Result<Versioned<Document>> {
        let (_, snapshot) = self.platform(false)?;
        Ok(Versioned {
            revision: snapshot.revision,
            value: snapshot.document.clone(),
        })
    }

    fn publisher(&self, expected: i64) -> Result<&Manager> {
        let (manager, snapshot) = self.platform(true)?;
        if expected != snapshot.revision {
            return Err(crate::config::conflict());
        }
        Ok(manager)
    }

    pub async fn preview(&self, request: Versioned<Document>) -> Result<Preview> {
        self.publisher(request.revision)?
            .preview(request.revision, request.value)
            .await
    }

    pub async fn publish(&self, request: Publish<Document>) -> Result<i64> {
        self.publisher(request.expected_revision)?
            .publish(request.expected_revision, request.value)
            .await
    }

    pub async fn refresh(&self) -> Result<i64> {
        self.platform(true)?.0.refresh().await
    }

    pub fn organization_offers(&self) -> Result<organization::Offers> {
        self.require_admin()?;
        let (_, snapshot) = self.managed()?;
        let owner = self.organization_id().ok_or(ManagementError::Forbidden)?;
        let rules = organization::read(&snapshot.document, owner, &self.policy_caller()?)?;
        let mut choices = snapshot
            .document
            .offers
            .get(owner)
            .cloned()
            .unwrap_or_default();
        choices.before_sell = None;
        choices.before_strategy = None;
        choices.before_rewrite = None;
        if rules.sell.is_none() {
            choices.sell.clear();
        }
        if rules.strategies.is_none() {
            choices.strategies.clear();
        }
        if rules.rewrites.is_none() {
            choices.rewrites.clear();
        }
        Ok(choices)
    }

    pub fn organization_rules(&self) -> Result<Versioned<OrganizationRules>> {
        self.require_admin()?;
        let (_, snapshot) = self.managed()?;
        let owner = self.organization_id().ok_or(ManagementError::Forbidden)?;
        let value = organization::read(&snapshot.document, owner, &self.policy_caller()?)?;
        Ok(Versioned {
            revision: snapshot.revision,
            value,
        })
    }

    pub async fn publish_organization_rules(
        &self,
        request: Publish<OrganizationRules>,
    ) -> Result<i64> {
        self.require_admin()?;
        let (manager, snapshot) = self.managed()?;
        let owner = self.organization_id().ok_or(ManagementError::Forbidden)?;
        if request.expected_revision != snapshot.revision {
            return Err(crate::config::conflict());
        }
        let mut document = snapshot.document.clone();
        organization::replace(&mut document, owner, &self.policy_caller()?, request.value)?;
        if document.accounting.rules == snapshot.document.accounting.rules
            && document.accounting.constraints == snapshot.document.accounting.constraints
        {
            if self.store.config_revision().await? != snapshot.revision {
                return Err(crate::config::conflict());
            }
            return Ok(snapshot.revision);
        }
        manager
            .publish(snapshot.revision, document)
            .await
            .map_err(|error| match error {
                ManagementError::InvalidField { .. } => {
                    invalid("rules", "invalid organization configuration")
                }
                other => other,
            })
    }
}

impl Management for Session {
    async fn providers(&self, query: ListProviders) -> Result<Page<Provider>> {
        let caller = self.policy_caller()?;
        let (_, snapshot) = self.managed()?;
        let search = query.search.unwrap_or_default().to_lowercase();
        let mut providers = Vec::new();
        for p in &snapshot.document.providers {
            if query.cursor.as_ref().is_some_and(|id| p.id <= *id) {
                continue;
            }
            let resource = Resource {
                id: Some(&p.id),
                ..Default::default()
            };
            if caller.manage(Action::ManageProviders, &resource).is_err() {
                continue;
            }
            if search.is_empty()
                || [&p.id, &p.name, &p.channel]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&search))
            {
                providers.push(p);
            }
        }
        providers.sort_unstable_by_key(|p| &p.id);
        let limit = query.limit.get().min(super::MAX_PAGE) as usize;
        let next_cursor = (providers.len() > limit).then(|| providers[limit - 1].id.clone());
        let items = providers
            .into_iter()
            .take(limit)
            .map(|p| Provider {
                id: p.id.clone(),
                name: p.name.clone(),
                channel: p.channel.clone(),
                enabled: p.enabled,
            })
            .collect();
        Ok(Page { items, next_cursor })
    }
}
