//! Account quota as the operator sees it: queries, reset credits and rechecks.
use super::supply::{Observer, now_ms};
use crate::{
    cache::{Cache, CasOutcome, Replacement},
    channel::builtin::{
        Account, Outcome, Provider, QuotaReport, Redeem, Redeemed, ResetError, Resets,
    },
    config::Manager,
    management::ManagementError,
    standard::{Channels, CredentialError},
    store::supply::Source,
};
use futures_util::StreamExt;
use std::{sync::Arc, time::Duration};

const REMEMBER: Duration = Duration::from_secs(86_400);

fn conflict(reason: &str) -> ManagementError {
    ManagementError::Conflict {
        reason: reason.into(),
    }
}

fn unsupported() -> ManagementError {
    ManagementError::InvalidField {
        field: "profile".into(),
        reason: "the channel has no quota resets".into(),
    }
}

/// A configuration preview may construct endpoints but never changes the
/// models used by quota decisions. Only read the published revision here.
fn models(manager: &Manager, name: &str, id: &str) -> Vec<String> {
    manager
        .snapshot()
        .document
        .providers
        .iter()
        .filter(|p| {
            p.enabled
                && p.profile.as_deref() == Some(name)
                && p.credentials.iter().any(|c| c.id == id)
        })
        .flat_map(|p| p.upstream_models().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

async fn query(
    provider: &Arc<Provider>,
    account: &Arc<Account>,
    models: &[String],
    observer: &Observer,
) -> Result<QuotaReport, ManagementError> {
    let sent = now_ms();
    let quota = provider
        .quota(account, models)
        .await
        .map_err(|_| ManagementError::Unavailable)?;
    observer
        .record(&account.id, quota.limits, Source::Query, sent)
        .await;
    Ok(quota.report)
}

impl Channels {
    async fn held(
        &self,
        manager: &Manager,
        name: &str,
        id: &str,
    ) -> Result<(Arc<Provider>, Arc<Account>), ManagementError> {
        let provider = Arc::new(self.account_provider(&manager.snapshot(), name, id).await?);
        let account = self
            .credentials
            .vendor(id, &provider)
            .await
            .map_err(|_| ManagementError::Unavailable)?;
        Ok((provider, account))
    }

    pub async fn refresh(
        &self,
        manager: &Manager,
        name: &str,
        id: &str,
    ) -> Result<(), ManagementError> {
        let provider = Arc::new(self.account_provider(&manager.snapshot(), name, id).await?);
        self.credentials
            .refresh(id, &provider)
            .await
            .map_err(|error| match error {
                CredentialError::NotFound => ManagementError::NotFound,
                CredentialError::Unrefreshable => ManagementError::InvalidField {
                    field: "credential".into(),
                    reason: "the credential cannot be refreshed".into(),
                },
                CredentialError::Rejected => ManagementError::Conflict {
                    reason: "the vendor refused the refresh, sign in again".into(),
                },
                _ => ManagementError::Unavailable,
            })
    }

    pub async fn quota(
        &self,
        manager: &Manager,
        name: &str,
        id: &str,
    ) -> Result<QuotaReport, ManagementError> {
        let (provider, account) = self.held(manager, name, id).await?;
        query(
            &provider,
            &account,
            &models(manager, name, id),
            &self.observer,
        )
        .await
    }

    /// Lists reset credits without spending any.
    pub async fn resets(
        &self,
        manager: &Manager,
        name: &str,
        id: &str,
    ) -> Result<Resets, ManagementError> {
        let (provider, account) = self.held(manager, name, id).await?;
        provider
            .resets(&account)
            .await
            .map_err(|error| match error {
                ResetError::Unsupported => unsupported(),
                _ => ManagementError::Unavailable,
            })
    }

    /// Spends one reset credit. A request ID is sent at most once: repeating it
    /// returns the first result.
    pub async fn reset(
        &self,
        manager: &Manager,
        name: &str,
        id: &str,
        request: Redeem,
    ) -> Result<Redeemed, ManagementError> {
        let valid = (1..=128).contains(&request.request_id.len())
            && request.request_id.bytes().all(|b| b.is_ascii_graphic());
        if !valid {
            return Err(ManagementError::InvalidField {
                field: "request_id".into(),
                reason: "expected 1 to 128 printable ASCII characters".into(),
            });
        }
        let (provider, account) = self.held(manager, name, id).await?;
        let redemption = Redemption {
            key: format!("vendor-reset:{}:{id}:{}", id.len(), request.request_id),
            cache: self.cache.clone(),
            observer: self.observer.clone(),
            provider,
            account,
            models: models(manager, name, id),
        };
        // The credit is spent even if the operator disconnects.
        tokio::spawn(async move { redemption.run(request).await })
            .await
            .map_err(|_| ManagementError::Unavailable)?
    }

    /// Whether the channel can continue a limit on paid balance.
    pub fn paid_usage(&self, name: &str, id: &str) -> Result<bool, ManagementError> {
        let profile = self.profiles.get(name).ok_or(ManagementError::NotFound)?;
        if !profile.credential_ids.contains(id) {
            return Err(ManagementError::Forbidden);
        }
        Ok(profile.vendor.is_some()
            && crate::channel::builtin::catalog()
                .any(|channel| channel.id == profile.channel && channel.capabilities.paid_usage))
    }

    /// Queries the accounts whose exhausted limit has no known end, such as a
    /// spent balance, or a distant one that may come early. The store spaces the attempts.
    pub async fn recheck(&self, manager: &Manager) {
        let Some(store) = &self.observer.store else {
            return;
        };
        let due = match store.claim_supply_checks(now_ms()).await {
            Ok(due) => due,
            Err(error) => {
                tracing::warn!(%error, "cannot list channel limits to check");
                return;
            }
        };
        futures_util::stream::iter(&due)
            .for_each_concurrent(8, |subject| async move {
                let Some(id) = subject.as_str().strip_prefix("credential:") else {
                    return;
                };
                let snapshot = manager.snapshot();
                if snapshot.accounting.credential_policy(id).disabled {
                    return;
                }
                let Some(name) = snapshot
                    .document
                    .providers
                    .iter()
                    .filter(|provider| {
                        provider.enabled && provider.credentials.iter().any(|cred| cred.id == id)
                    })
                    .filter_map(|p| p.profile.as_deref())
                    .find(|name| {
                        self.profiles
                            .get(name)
                            .is_some_and(|profile| profile.vendor.is_some())
                    })
                else {
                    return;
                };
                if let Err(error) = self.quota(manager, name, id).await {
                    tracing::debug!(credential = %id, %error, "channel limit check failed");
                }
            })
            .await;
    }
}

struct Redemption {
    key: String,
    cache: Arc<dyn Cache>,
    observer: Arc<Observer>,
    provider: Arc<Provider>,
    account: Arc<Account>,
    models: Vec<String>,
}

impl Redemption {
    async fn run(self, request: Redeem) -> Result<Redeemed, ManagementError> {
        if let Some(earlier) = self.claim().await? {
            return Ok(earlier);
        }
        let result = match self.provider.redeem(&self.account, &request).await {
            Ok(result) => result,
            Err(ResetError::Uncertain) => {
                return Err(conflict(
                    "the vendor did not confirm the reset; list the credits before trying again",
                ));
            }
            Err(error) => {
                // Nothing was sent, so the ID can be used again.
                let _ = self.cache.delete(&self.key).await;
                return Err(match error {
                    ResetError::Unsupported => unsupported(),
                    ResetError::NotOffered => conflict("this reset is not available now"),
                    _ => ManagementError::Unavailable,
                });
            }
        };
        if let Ok(value) = serde_json::to_vec(&result) {
            let _ = self.cache.put(&self.key, value, REMEMBER).await;
        }
        if result.outcome == Outcome::Reset {
            self.settle(result.clears.as_deref()).await;
        }
        Ok(result)
    }

    /// Returns the result of an earlier request with this ID.
    async fn claim(&self) -> Result<Option<Redeemed>, ManagementError> {
        let unavailable = |_| ManagementError::Unavailable;
        let claim = Replacement {
            value: Vec::new(),
            ttl: REMEMBER,
        };
        let claimed = self
            .cache
            .compare_exchange(&self.key, None, Some(claim))
            .await
            .map_err(unavailable)?;
        if claimed != CasOutcome::Conflict {
            return Ok(None);
        }
        let earlier = self.cache.get(&self.key).await.map_err(unavailable)?;
        earlier
            .and_then(|entry| serde_json::from_slice(&entry.value).ok())
            .map(Some)
            .ok_or_else(|| conflict("this request ID was already sent without a confirmed result"))
    }

    /// The credit is spent, so nothing here can fail the redemption.
    async fn settle(&self, clears: Option<&[String]>) {
        if let Err(error) = self.observer.reopen(&self.account.id, clears).await {
            tracing::warn!(credential = %self.account.id, %error, "could not reopen limits");
        }
        if let Err(error) = query(&self.provider, &self.account, &self.models, &self.observer).await
        {
            tracing::debug!(credential = %self.account.id, %error, "no quota after a reset");
        }
    }
}
