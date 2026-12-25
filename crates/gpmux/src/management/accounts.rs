//! Accounts, organizations, keys and policy trials for a signed-in user.
//!
//! The policy must allow every action, including `manage_keys` on `own` keys.
//! Only leaving an organization needs no rule. In the selected organization,
//! managing it also takes an owner or administrator role. Platform operations require a personal sign-in with platform-wide authority.
mod configuration;
use super::{ManagementError, Page};
use crate::{billing::pricing, engine::accounting::Accounting, metering::Usage, store::ledger};
use crate::{
    billing::{
        Access, Identity,
        policy::{self, Candidate, Effect, ManagementAction as Action, Resource},
    },
    store::{
        self, Store,
        identity::{
            self, Account, Caller, Key, KeyQuery, KeySettings, Member, Operator, Organization, Role,
        },
    },
};
pub use configuration::*;
use serde::{Deserialize, Serialize};
use std::{num::NonZeroU32, sync::Arc};
use web_time::{SystemTime, UNIX_EPOCH};

type Result<T, E = ManagementError> = std::result::Result<T, E>;

const MAX_PAGE: u32 = 200;

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AccountView {
    pub account: Account,
    pub role: Option<Role>,
    /// What the user can select besides the personal account.
    pub organizations: Vec<Membership>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Membership {
    pub organization: Organization,
    pub role: Role,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct ListKeys {
    /// List the keys of all members of the selected organization.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub all_members: bool,
    pub cursor: Option<String>,
    pub limit: NonZeroU32,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct IssuedKey {
    pub key: Key,
    /// Shown only once.
    pub secret: String,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RotatedKey {
    pub secret: String,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct ListOrganizations {
    pub cursor: Option<String>,
    pub limit: NonZeroU32,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CreateOrganization {
    pub id: String,
    pub name: String,
    pub owner_id: String,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct TrialRequest {
    /// The selected account by default. Others take `manage_permissions`.
    pub account: Option<Account>,
    pub key_id: Option<String>,
    pub operation: String,
    pub public_model: Option<String>,
    pub candidates: Vec<TrialTarget>,
    /// Optional simulated usage in the public model's units.
    pub delivered: Option<Usage>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct TrialTarget {
    pub provider: String,
    pub channel: String,
    pub upstream_model: Option<String>,
    /// Takes `manage_credentials`. Costs and upstream limits depend on it.
    pub credential: Option<String>,
}

/// Fields the user may not see are absent.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct TrialReport {
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategies: Option<Vec<RulePlan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Vec<String>>,
    /// In the order of the request.
    pub candidates: Vec<TrialOutcome>,
}

/// The first entry of `permissions`, `prices` and `costs` decides. The others
/// match but are covered by it.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct TrialOutcome {
    pub allowed: bool,
    /// Denied by the visibility of an object, whatever the permissions say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restricted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<PermissionMatch>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prices: Option<Vec<RulePlan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simulated_sale: Option<Result<pricing::Charge, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub costs: Option<Vec<RulePlan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller_limits: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_limits: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewrites: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PermissionMatch {
    pub rule: String,
    pub effect: Effect,
    pub priority: i32,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RulePlan {
    pub rule: String,
    pub plan: String,
}

/// A user the host authenticated interactively, or a key whose policy names
/// management actions. Never build it from a grant. Pass the current policy on
/// every request.
#[derive(Clone)]
pub struct SignIn {
    source: Source,
    who: Who,
}

#[derive(Clone)]
enum Who {
    User(String),
    Key(Caller),
}

#[derive(Clone)]
enum Source {
    Fixed(Store, Arc<Accounting>),
    Managed(crate::config::Manager),
}

impl SignIn {
    pub fn new(store: Store, accounting: Arc<Accounting>, user_id: String) -> Self {
        Self {
            source: Source::Fixed(store, accounting),
            who: Who::User(user_id),
        }
    }

    pub(crate) fn managed(manager: crate::config::Manager, user_id: String) -> Self {
        Self {
            source: Source::Managed(manager),
            who: Who::User(user_id),
        }
    }

    pub(crate) fn key(manager: crate::config::Manager, caller: Caller) -> Self {
        Self {
            source: Source::Managed(manager),
            who: Who::Key(caller),
        }
    }

    /// Act personally, or as a member of one organization. A key only acts for
    /// the account it belongs to.
    pub async fn select(&self, organization_id: Option<String>) -> Result<Session> {
        let (store, accounting, managed) = match &self.source {
            Source::Fixed(store, accounting) => (store.clone(), accounting.clone(), None),
            Source::Managed(manager) => {
                let snapshot = manager.snapshot();
                (
                    manager.store().clone(),
                    snapshot.accounting.clone(),
                    Some((manager.clone(), snapshot)),
                )
            }
        };
        let caller = match &self.who {
            Who::User(user_id) => {
                let account = Account {
                    user_id: user_id.clone(),
                    organization_id,
                };
                store.authenticate_session(&account).await?
            }
            Who::Key(caller) => {
                let own = &caller.identity.organization_id;
                (organization_id.is_none() || organization_id == *own).then(|| caller.clone())
            }
        };
        Ok(Session {
            store,
            accounting,
            managed,
            caller: caller.ok_or(ManagementError::Forbidden)?,
        })
    }
}

/// The verified account of one request. Select again for the next one.
pub struct Session {
    managed: Option<(crate::config::Manager, Arc<crate::config::Snapshot>)>,
    store: Store,
    accounting: Arc<Accounting>,
    caller: Caller,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct BillingReport {
    pub from_ms: i64,
    pub until_ms: i64,
    pub by: Option<ledger::Dimension>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub all_members: bool,
}

impl Session {
    /// Check a platform operation without side effects. Organization accounts
    /// are refused whatever their rules say.
    pub fn authorize(&self, action: Action, id: Option<&str>) -> Result<()> {
        if self.organization_id().is_some() {
            return Err(ManagementError::Forbidden);
        }
        let resource = Resource {
            id,
            ..Default::default()
        };
        allow(&self.policy_caller()?, action, resource)
    }

    /// Select the widest usage scope granted by the active policy.
    pub fn usage_owner(&self) -> Result<Option<&str>> {
        if self.authorize(Action::ViewUsage, None).is_ok() {
            return Ok(None);
        }
        allow(
            &self.policy_caller()?,
            Action::ViewUsage,
            Resource {
                id: None,
                organization: self.organization_id(),
                user: Some(self.user_id()),
            },
        )?;
        Ok(Some(self.user_id()))
    }

    /// Receivables only. The authenticated account defines the scope even
    /// when an operator has access to several organizations.
    pub async fn billing(&self, report: BillingReport) -> Result<Vec<ledger::Stats>> {
        let caller = self.policy_caller()?;
        let org = self.organization_id();
        let access = if report.all_members {
            let id = org.ok_or_else(|| invalid("all_members", "select an organization"))?;
            if !self
                .caller
                .role
                .is_some_and(|role| role.administers() || role == Role::Billing)
            {
                return Err(ManagementError::Forbidden);
            }
            allow(&caller, Action::ViewBilling, in_organization(id, None))?;
            ledger::LedgerAccess::Organization(id)
        } else {
            allow(
                &caller,
                Action::ViewBilling,
                Resource {
                    organization: org,
                    user: Some(self.user_id()),
                    id: None,
                },
            )?;
            ledger::LedgerAccess::from(&self.caller.identity)
        };
        let query = ledger::LedgerQuery {
            from_ms: Some(report.from_ms),
            until_ms: Some(report.until_ms),
            ..Default::default()
        };
        Ok(self.store.ledger_stats(access, &query, report.by).await?)
    }

    pub async fn account(&self) -> Result<AccountView> {
        let Identity {
            user_id,
            organization_id,
            ..
        } = &self.caller.identity;
        let organizations = self.store.memberships(user_id).await?;
        Ok(AccountView {
            account: Account {
                user_id: user_id.clone(),
                organization_id: organization_id.clone(),
            },
            role: self.caller.role,
            organizations: organizations
                .into_iter()
                .map(|(organization, role)| Membership { organization, role })
                .collect(),
        })
    }

    /// A page may hold fewer keys than requested. Continue while there is a cursor.
    pub async fn keys(&self, query: ListKeys) -> Result<Page<Key>> {
        let organization = self.organization_id();
        if query.all_members && organization.is_none() {
            return Err(invalid("all_members", "select an organization"));
        }
        if query.all_members {
            self.require_admin()?;
        }
        let user = (!query.all_members).then_some(self.user_id());
        let caller = self.policy_caller()?;
        let resource = Resource {
            id: None,
            organization,
            user,
        };
        allow(&caller, Action::ManageKeys, resource)?;
        let before = query
            .cursor
            .as_deref()
            .map(|cursor| {
                let (time, id) = cursor.split_once('.')?;
                Some((time.parse().ok()?, id))
            })
            .map(|cursor| cursor.ok_or_else(|| invalid("cursor", "malformed")))
            .transpose()?;
        let limit = query.limit.get().min(MAX_PAGE);
        let mut items = self
            .store
            .keys(KeyQuery {
                user_id: user,
                scope: organization
                    .map_or(store::UsageScope::Personal, store::UsageScope::Organization),
                before,
                limit: limit.into(),
            })
            .await?;
        let next_cursor = next(&items, limit, |key| {
            format!("{}.{}", key.created_at_ms, key.id)
        });
        items.retain(|key| {
            let resource = Resource {
                id: Some(&key.id),
                organization,
                user: Some(&key.user_id),
            };
            caller.manage(Action::ManageKeys, &resource).is_ok()
        });
        Ok(Page { items, next_cursor })
    }

    /// Issue a key that belongs to the selected account for good.
    pub async fn create_key(&self, settings: KeySettings) -> Result<IssuedKey> {
        let resource = Resource {
            id: None,
            organization: self.organization_id(),
            user: Some(self.user_id()),
        };
        allow(&self.policy_caller()?, Action::ManageKeys, resource)?;
        let account = Account {
            user_id: self.user_id().to_owned(),
            organization_id: self.organization_id().map(str::to_owned),
        };
        let now_ms = now_ms()?;
        self.check_settings(&settings)?;
        let (key, secret) = self.store.create_key(&account, settings, now_ms).await?;
        Ok(IssuedKey { key, secret })
    }

    /// `owner` is another member of the selected account's organization.
    pub async fn update_key(
        &self,
        id: &str,
        owner: Option<&str>,
        settings: KeySettings,
    ) -> Result<()> {
        let operator = self.key_operator(id, owner).await?;
        self.check_settings(&settings)?;
        Ok(self.store.update_key(operator, id, settings).await?)
    }

    pub async fn revoke_key(&self, id: &str, owner: Option<&str>) -> Result<()> {
        let operator = self.key_operator(id, owner).await?;
        Ok(self.store.revoke_key(operator, id).await?)
    }

    /// Only for the user's own keys. The secret would let anyone else act as the owner.
    pub async fn rotate_key(&self, id: &str) -> Result<RotatedKey> {
        let operator = self.key_operator(id, None).await?;
        let key = self.store.key_info(id).await?;
        self.check_escalation(key.and_then(|key| key.policy_id).as_deref())?;
        let secret = self.store.rotate_key(operator, id).await?;
        Ok(RotatedKey { secret })
    }

    /// All organizations of the platform.
    pub async fn organizations(&self, query: ListOrganizations) -> Result<Page<Organization>> {
        let caller = self.policy_caller()?;
        allow(&caller, Action::ManageOrganizations, Resource::default())?;
        let limit = query.limit.get().min(MAX_PAGE);
        let mut items = self
            .store
            .organizations(query.cursor.as_deref(), limit.into())
            .await?;
        let next_cursor = next(&items, limit, |item| item.id.clone());
        items.retain(|item| {
            let resource = in_organization(&item.id, Some(&item.id));
            caller
                .manage(Action::ManageOrganizations, &resource)
                .is_ok()
        });
        Ok(Page { items, next_cursor })
    }

    pub async fn create_organization(&self, new: CreateOrganization) -> Result<()> {
        self.require_platform(&new.id)?;
        let created = self
            .store
            .create_organization(&new.id, &new.name, &new.owner_id);
        Ok(created.await?)
    }

    pub async fn rename_organization(&self, id: &str, name: &str) -> Result<()> {
        let operator = self.organization_operator(Action::ManageOrganizations, id, Some(id))?;
        Ok(self.store.rename_organization(operator, id, name).await?)
    }

    pub async fn set_organization_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        self.require_platform(id)?;
        let found = self.store.set_organization_enabled(id, enabled).await?;
        found.then_some(()).ok_or(ManagementError::NotFound)
    }

    pub async fn members(&self, organization_id: &str) -> Result<Vec<Member>> {
        self.organization_operator(Action::ManageMembers, organization_id, None)?;
        Ok(self.store.members(organization_id).await?)
    }

    pub async fn set_member(&self, organization_id: &str, user_id: &str, role: Role) -> Result<()> {
        let operator =
            self.organization_operator(Action::ManageMembers, organization_id, Some(user_id))?;
        let changed = self
            .store
            .set_member(operator, organization_id, user_id, role);
        Ok(changed.await?)
    }

    /// Users may always remove themselves.
    pub async fn remove_member(&self, organization_id: &str, user_id: &str) -> Result<()> {
        let operator = if user_id == self.user_id() {
            Operator::User(user_id)
        } else {
            self.organization_operator(Action::ManageMembers, organization_id, Some(user_id))?
        };
        let removed = self.store.remove_member(operator, organization_id, user_id);
        Ok(removed.await?)
    }

    /// Evaluate a session or the policy of a key bound to the same account.
    pub async fn trial(&self, request: TrialRequest) -> Result<TrialReport> {
        let caller = self.policy_caller()?;
        let other = request.account.as_ref().filter(|account| {
            account.user_id != self.user_id()
                || account.organization_id.as_deref() != self.organization_id()
        });
        let other = match other {
            Some(account) => {
                let resource = Resource {
                    id: None,
                    organization: account.organization_id.as_deref(),
                    user: Some(&account.user_id),
                };
                allow(&caller, Action::ManagePermissions, resource)?;
                let found = self.store.authenticate_session(account).await?;
                Some(found.ok_or(ManagementError::NotFound)?.identity)
            }
            None => None,
        };
        let subject = other.as_ref().unwrap_or(&self.caller.identity);
        let mut candidates = Vec::with_capacity(request.candidates.len());
        for target in &request.candidates {
            if let Some(id) = &target.credential {
                if id.is_empty() {
                    return Err(invalid("credential", "empty credential ID"));
                }
                let resource = Resource {
                    id: Some(id),
                    ..Default::default()
                };
                allow(&caller, Action::ManageCredentials, resource)?;
            }
            let candidate = Candidate {
                provider: &target.provider,
                channel: &target.channel,
                upstream_model: target.upstream_model.as_deref(),
            };
            candidates.push((candidate, target.credential.as_deref().unwrap_or_default()));
        }

        let resource = Resource {
            id: None,
            organization: subject.organization_id.as_deref(),
            user: Some(&subject.user_id),
        };
        let sees = |action| caller.manage(action, &resource).is_ok();
        let permissions = sees(Action::ManagePermissions);
        let prices = sees(Action::ManagePrices);
        let costs = sees(Action::ViewCosts);
        let limits = sees(Action::ManageLimits);
        let rewrites = sees(Action::ManageRewrites);
        // Upstream limits belong to the platform, not to the account.
        let upstream_limits = caller
            .manage(Action::ManageLimits, &Resource::default())
            .is_ok();

        let key_identity;
        let key = match request.key_id {
            Some(id) => {
                allow(
                    &caller,
                    Action::ManageKeys,
                    Resource {
                        id: Some(&id),
                        ..resource
                    },
                )?;
                let now = now_ms()?;
                let info = self
                    .store
                    .key_info(&id)
                    .await?
                    .filter(|k| {
                        k.user_id == subject.user_id
                            && k.organization_id == subject.organization_id
                            && !k.revoked
                            && k.expires_at_ms.is_none_or(|at| at > now)
                    })
                    .ok_or(ManagementError::NotFound)?;
                key_identity = Identity {
                    access: crate::billing::Access::Key(id),
                    ..subject.clone()
                };
                Some((&key_identity, info.policy_id))
            }
            None => None,
        };
        let (identity, policy_id) = key.unwrap_or((subject, None));
        let subject = self
            .accounting
            .policy
            .restricted(identity, policy_id.as_deref(), None)
            .map_err(|_| ManagementError::Forbidden)?;
        let trial = subject.trial(
            &request.operation,
            request.public_model.as_deref(),
            &candidates,
        );
        let at = now_ms()?;
        let outcomes = trial.candidates.into_iter().zip(&request.candidates);
        Ok(TrialReport {
            revision: trial.revision,
            strategies: sees(Action::ManageStrategies).then(|| ranked(trial.strategy)),
            limits: limits.then(|| owned(trial.limits)),
            candidates: outcomes
                .map(|(outcome, target)| {
                    let supply = target.credential.is_some();
                    TrialOutcome {
                        allowed: outcome.denial.is_none(),
                        restricted: permissions
                            .then_some(outcome.denial == Some(policy::Denial::Restricted)),
                        permissions: permissions.then(|| {
                            let hits = outcome.permissions.into_iter();
                            hits.map(|hit| PermissionMatch {
                                rule: hit.rule.to_owned(),
                                effect: hit.permission.effect,
                                priority: hit.permission.priority,
                            })
                            .collect()
                        }),
                        simulated_sale: if prices && outcome.denial.is_none() {
                            request.delivered.as_ref().map(|usage| {
                                let choice = outcome
                                    .price
                                    .selected
                                    .ok_or_else(|| "unpriced".to_owned())?;
                                self.accounting
                                    .prices
                                    .trial(
                                        choice.plan,
                                        request.public_model.as_deref(),
                                        &request.operation,
                                        at,
                                        &pricing::Evidence::new(usage),
                                    )
                                    .map_err(|e| e.to_string())
                            })
                        } else {
                            None
                        },
                        prices: prices.then(|| ranked(outcome.price)),
                        costs: (costs && supply).then(|| ranked(outcome.cost)),
                        caller_limits: limits.then(|| owned(outcome.caller_limits)),
                        upstream_limits: (upstream_limits && supply)
                            .then(|| owned(outcome.upstream_limits)),
                        rewrites: rewrites.then(|| owned(outcome.rewrites)),
                    }
                })
                .collect(),
        })
    }

    fn require_admin(&self) -> Result<()> {
        self.caller
            .role
            .is_some_and(Role::administers)
            .then_some(())
            .ok_or(ManagementError::Forbidden)
    }

    fn check_settings(&self, settings: &KeySettings) -> Result<()> {
        if let Some(id) = &settings.policy_id {
            self.accounting
                .policy
                .ceiling(id)
                .map_err(|_| invalid("policy_id", "unknown key policy"))?;
        }
        self.check_escalation(settings.policy_id.as_deref())
    }

    /// Whether the limits of a key can be exceeded anyway. Whoever publishes
    /// the configuration sets those limits.
    pub fn unrestricted(&self) -> bool {
        self.interactive() || self.authorize(Action::ManageConfiguration, None).is_ok()
    }

    /// A key must not hand out more than its own policy allows.
    fn check_escalation(&self, policy_id: Option<&str>) -> Result<()> {
        (self.unrestricted() || self.caller.policy_id.as_deref() == policy_id)
            .then_some(())
            .ok_or(ManagementError::Forbidden)
    }

    pub fn interactive(&self) -> bool {
        self.caller.identity.access == Access::Session
    }

    pub fn user_id(&self) -> &str {
        &self.caller.identity.user_id
    }

    fn organization_id(&self) -> Option<&str> {
        self.caller.identity.organization_id.as_deref()
    }

    fn policy_caller(&self) -> Result<policy::Caller<'_>> {
        if self
            .managed
            .as_ref()
            .is_some_and(|(manager, snapshot)| manager.snapshot().revision != snapshot.revision)
        {
            return Err(ManagementError::Conflict {
                reason: "select the account again after a configuration change".into(),
            });
        }
        self.accounting
            .caller(&self.caller, None)
            .map_err(|_| ManagementError::Unavailable)
    }

    /// Find the key under the selected account, because the store checks only its user.
    async fn key_operator(&self, id: &str, owner: Option<&str>) -> Result<Operator<'_>> {
        let organization = self.organization_id();
        let owner = owner.unwrap_or(self.user_id());
        if owner != self.user_id() {
            self.require_admin()?;
        }
        let resource = Resource {
            id: Some(id),
            organization,
            user: Some(owner),
        };
        allow(&self.policy_caller()?, Action::ManageKeys, resource)?;
        self.store
            .key_info(id)
            .await?
            .filter(|key| key.user_id == owner && key.organization_id.as_deref() == organization)
            .ok_or(ManagementError::NotFound)?;
        Ok(if owner == self.user_id() {
            Operator::User(self.user_id())
        } else {
            Operator::Platform
        })
    }

    fn organization_operator(
        &self,
        action: Action,
        organization_id: &str,
        id: Option<&str>,
    ) -> Result<Operator<'_>> {
        let resource = in_organization(organization_id, id);
        allow(&self.policy_caller()?, action, resource)?;
        match self.organization_id() {
            Some(current) if current == organization_id => {
                self.require_admin()?;
                Ok(Operator::User(self.user_id()))
            }
            Some(_) => Err(ManagementError::Forbidden),
            None => {
                allow(&self.policy_caller()?, action, Resource::default())?;
                Ok(Operator::Platform)
            }
        }
    }

    /// A role within the organization does not permit platform operations on it.
    fn require_platform(&self, organization_id: &str) -> Result<()> {
        let id = Some(organization_id);
        match self.organization_operator(Action::ManageOrganizations, organization_id, id)? {
            Operator::Platform => Ok(()),
            Operator::User(_) => Err(ManagementError::Forbidden),
        }
    }
}

fn now_ms() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ManagementError::Unavailable)?
        .as_millis() as i64)
}

fn allow(caller: &policy::Caller<'_>, action: Action, resource: Resource<'_>) -> Result<()> {
    caller
        .manage(action, &resource)
        .map(drop)
        .map_err(|_| ManagementError::Forbidden)
}

fn in_organization<'a>(organization_id: &'a str, id: Option<&'a str>) -> Resource<'a> {
    Resource {
        id,
        organization: Some(organization_id),
        user: None,
    }
}

fn next<T>(items: &[T], limit: u32, cursor: impl Fn(&T) -> String) -> Option<String> {
    items
        .last()
        .filter(|_| items.len() == limit as usize)
        .map(cursor)
}

fn ranked(ranking: policy::Ranking<'_>) -> Vec<RulePlan> {
    let matches = ranking.selected.into_iter().chain(ranking.covered);
    matches
        .map(|item| RulePlan {
            rule: item.rule.to_owned(),
            plan: item.plan.to_owned(),
        })
        .collect()
}

fn owned(ids: Vec<&str>) -> Vec<String> {
    ids.into_iter().map(str::to_owned).collect()
}

fn invalid(field: &str, reason: &str) -> ManagementError {
    ManagementError::InvalidField {
        field: field.to_owned(),
        reason: reason.to_owned(),
    }
}

impl From<identity::Error> for ManagementError {
    fn from(error: identity::Error) -> Self {
        match error {
            identity::Error::Forbidden => Self::Forbidden,
            identity::Error::NotFound => Self::NotFound,
            identity::Error::LastOwner => Self::Conflict {
                reason: error.to_string(),
            },
            identity::Error::Store(error) => error.into(),
            error => {
                tracing::error!(%error, "account management failed");
                Self::Unavailable
            }
        }
    }
}

impl From<store::Error> for ManagementError {
    fn from(error: store::Error) -> Self {
        if let store::Error::Conflict = error {
            return Self::Conflict {
                reason: error.to_string(),
            };
        }
        tracing::error!(?error, "account management failed");
        Self::Unavailable
    }
}
