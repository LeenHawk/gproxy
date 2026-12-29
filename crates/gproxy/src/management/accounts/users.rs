//! What an account may use, and the accounts of other users.
use super::{
    Action, IssuedKey, KeySecret, ManagementError, Membership, Resource, Result, Session, allow,
    next, now_ms,
};
use crate::{
    billing::{Access, Identity, policy, quota::Scope},
    config::organization,
    engine::accounting::Budget,
    management::Page,
    store::{
        self,
        identity::{Account, Key, KeyPrefix, KeyQuery, KeySettings, Operator, Role},
    },
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AccountAccess {
    /// Public models the account can call.
    pub models: Vec<String>,
    pub budgets: Vec<Budget>,
}

impl Session {
    async fn access_of(&self, caller: &policy::Caller<'_>) -> Result<AccountAccess> {
        let (_, snapshot) = self.managed()?;
        let budgets = self
            .accounting
            .budgets(&self.store, caller, now_ms()?)
            .await
            .map_err(|error| {
                tracing::error!(%error, "budgets cannot be read");
                ManagementError::Unavailable
            })?;
        Ok(AccountAccess {
            models: organization::models(&snapshot.document, caller),
            budgets,
        })
    }

    /// What several accounts use together is only shown to those who see its bills.
    pub async fn access(&self) -> Result<AccountAccess> {
        let mut access = self.access_of(&self.policy_caller()?).await?;
        let billing = self
            .caller
            .role
            .is_some_and(|role| role.administers() || role == Role::Billing);
        access.budgets.retain(|budget| match budget.scope {
            Scope::Shared => false,
            Scope::Organization => billing,
            _ => true,
        });
        Ok(access)
    }

    /// Without a user this covers what the whole organization uses.
    pub async fn account_access(
        &self,
        user: Option<String>,
        organization: Option<String>,
    ) -> Result<AccountAccess> {
        self.authorize(Action::ViewConfiguration, None)?;
        self.authorize(Action::ViewBilling, None)?;
        let whole = user.is_none();
        let identity = identity(user.unwrap_or_default(), organization);
        let mut access = self.access_of(&self.other(&identity)?).await?;
        if whole {
            access
                .budgets
                .retain(|budget| matches!(budget.scope, Scope::Organization | Scope::Shared));
        }
        Ok(access)
    }

    fn other<'a>(&'a self, identity: &'a Identity) -> Result<policy::Caller<'a>> {
        self.accounting
            .policy
            .caller(identity, &[])
            .map_err(|_| ManagementError::Unavailable)
    }

    /// Whether the user may see the configuration of the platform.
    pub fn administers(&self, user: &str) -> Result<bool> {
        let identity = identity(user.to_owned(), None);
        let caller = self.other(&identity)?;
        Ok(allow(&caller, Action::ViewConfiguration, Resource::default()).is_ok())
    }

    /// Whoever controls an account has its rights, so they must have them already.
    pub fn authorize_over(&self, user: &str, action: Action) -> Result<()> {
        self.authorize(action, Some(user))?;
        if user == self.user_id() {
            return Ok(());
        }
        let identity = identity(user.to_owned(), None);
        let other = self.other(&identity)?;
        for action in Action::ALL {
            if allow(&other, action, Resource::default()).is_ok() {
                self.authorize(action, None)?;
            }
        }
        Ok(())
    }

    pub async fn user_organizations(&self, user: &str) -> Result<Vec<Membership>> {
        self.authorize(Action::ManageUsers, Some(user))?;
        let rows = self.store.memberships(user).await?;
        Ok(rows
            .into_iter()
            .map(|(organization, role)| Membership { organization, role })
            .collect())
    }

    /// The keys of one user, for the personal account and for organizations.
    pub async fn user_keys(&self, user: &str, cursor: Option<&str>) -> Result<Page<Key>> {
        self.authorize(Action::ManageKeys, None)?;
        let before = super::key_cursor(cursor)?;
        let limit = super::MAX_PAGE;
        let items = self
            .store
            .keys(KeyQuery {
                user_id: Some(user),
                scope: store::UsageScope::All,
                before,
                limit: limit.into(),
            })
            .await?;
        let next_cursor = next(&items, limit, super::after_key);
        Ok(Page { items, next_cursor })
    }

    pub async fn create_user_key(
        &self,
        account: &Account,
        prefix: KeyPrefix,
        settings: KeySettings,
    ) -> Result<IssuedKey> {
        self.authorize(Action::ManageKeys, None)?;
        self.authorize_over(&account.user_id, Action::ManageUsers)?;
        self.check_settings(&settings)?;
        let seal = |id: &str, secret: &str| self.seal_key(id, secret);
        let (key, secret) = self
            .store
            .create_key(account, prefix, settings, now_ms()?, &seal)
            .await?;
        Ok(IssuedKey { key, secret })
    }

    pub async fn update_user_key(&self, user: &str, id: &str, settings: KeySettings) -> Result<()> {
        self.user_key(user, id).await?;
        self.check_settings(&settings)?;
        let operator = Operator::Platform;
        Ok(self.store.update_key(operator, id, settings).await?)
    }

    pub async fn revoke_user_key(&self, user: &str, id: &str) -> Result<()> {
        self.user_key(user, id).await?;
        Ok(self.store.revoke_key(Operator::Platform, id).await?)
    }

    /// Takes the same rights as issuing a key for the user.
    pub async fn user_key_secret(&self, user: &str, id: &str) -> Result<KeySecret> {
        let key = self.user_key(user, id).await?;
        self.authorize_over(user, Action::ManageUsers)?;
        self.check_escalation(key.policy_id.as_deref())?;
        self.open_key(id).await
    }

    async fn user_key(&self, user: &str, id: &str) -> Result<Key> {
        self.authorize(Action::ManageKeys, None)?;
        self.store
            .key_info(id)
            .await?
            .filter(|key| key.user_id == user)
            .ok_or(ManagementError::NotFound)
    }
}

fn identity(user_id: String, organization_id: Option<String>) -> Identity {
    Identity {
        user_id,
        organization_id,
        access: Access::Session,
    }
}
