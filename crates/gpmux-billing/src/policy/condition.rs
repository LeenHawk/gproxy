use super::{Caller, GroupKind, Request, Resource, Target};
use serde::{Deserialize, Serialize};

/// Omit both `ids` and `groups` to select everything. An explicit empty list selects nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    default,
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de> + Default")
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct Selector<T = String> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<T>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<String>>,
    pub exclude: Exclude<T>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    default,
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de> + Default")
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Exclude<T = String> {
    pub ids: Vec<T>,
    pub groups: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UpstreamModel {
    pub provider: String,
    pub model: String,
}

impl<T> Selector<T> {
    fn matches(&self, same: impl Fn(&T) -> bool, groups: &[&str]) -> bool {
        let any = |ids: &[T], selected: &[String]| {
            ids.iter().any(&same) || selected.iter().any(|id| groups.contains(&id.as_str()))
        };
        let included = (self.ids.is_none() && self.groups.is_none())
            || any(
                self.ids.as_deref().unwrap_or_default(),
                self.groups.as_deref().unwrap_or_default(),
            );
        included && !any(&self.exclude.ids, &self.exclude.groups)
    }

    pub(super) fn group_refs(&self, kind: GroupKind) -> impl Iterator<Item = (GroupKind, &str)> {
        let included = self.groups.iter().flatten();
        included
            .chain(&self.exclude.groups)
            .map(move |group| (kind, group.as_str()))
    }
}

/// The ownership bound to the current session, key or grant.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AccountScope"))]
pub enum Scope {
    #[default]
    Any,
    Personal,
    Only(Vec<String>),
    /// Every other organization, and personal use.
    Except(Vec<String>),
}

impl Scope {
    pub(super) fn matches(&self, organization: Option<&str>) -> bool {
        match self {
            Self::Any => true,
            Self::Personal => organization.is_none(),
            Self::Only(ids) => organization.is_some_and(|id| contains(ids, id)),
            Self::Except(ids) => !organization.is_some_and(|id| contains(ids, id)),
        }
    }
}

fn contains(ids: &[String], id: &str) -> bool {
    ids.iter().any(|item| item == id)
}

fn allows(ids: &Option<Vec<String>>, id: Option<&str>) -> bool {
    ids.as_ref()
        .is_none_or(|ids| id.is_some_and(|id| contains(ids, id)))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Audience {
    pub scope: Scope,
    pub users: Selector,
}

impl Audience {
    pub(super) fn matches(&self, caller: &Caller<'_>) -> bool {
        is_member(&self.scope, &self.users, caller)
    }
}

fn is_member(scope: &Scope, users: &Selector, caller: &Caller<'_>) -> bool {
    scope.matches(caller.identity.organization_id.as_deref())
        && users.matches(|id| *id == caller.identity.user_id, &caller.groups)
}

/// All fields must match. An operation without a model never belongs to a model group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct Condition {
    pub scope: Scope,
    pub users: Selector,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operations: Option<Vec<String>>,
    pub public_models: Selector,
    pub providers: Selector,
    pub upstream_models: Selector<UpstreamModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credentials: Option<Vec<String>>,
}

impl Condition {
    pub(super) fn matches_caller(&self, caller: &Caller<'_>) -> bool {
        allows(&self.keys, caller.identity.key_id()) && is_member(&self.scope, &self.users, caller)
    }

    pub(super) fn matches_request(&self, request: &Request<'_>) -> bool {
        allows(&self.operations, Some(request.operation))
            && self.matches_caller(request.caller)
            && self.public_models.matches(
                |id| Some(id.as_str()) == request.model,
                &request.model_groups,
            )
    }

    pub(super) fn matches_target(&self, target: &Target<'_>) -> bool {
        let candidate = &target.candidate;
        self.providers
            .matches(|id| id == candidate.provider, &target.provider_groups)
            && self.upstream_models.matches(
                |id| {
                    id.provider == candidate.provider
                        && Some(id.model.as_str()) == candidate.upstream_model
                },
                &target.model_groups,
            )
    }

    pub(super) fn matches_credential(&self, credential: &str) -> bool {
        allows(&self.credentials, Some(credential))
    }

    pub(super) fn request_only(&self) -> bool {
        self.providers == Selector::default()
            && self.upstream_models == Selector::default()
            && self.credentials.is_none()
    }

    pub(super) fn group_refs(&self) -> impl Iterator<Item = (GroupKind, &str)> {
        self.users
            .group_refs(GroupKind::User)
            .chain(self.providers.group_refs(GroupKind::Provider))
            .chain(self.public_models.group_refs(GroupKind::PublicModel))
            .chain(self.upstream_models.group_refs(GroupKind::UpstreamModel))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ManagementAction {
    ViewConfiguration,
    ManageConfiguration,
    ManageKeys,
    ManageMembers,
    ManageUsers,
    ManageOrganizations,
    ManageGroups,
    ManageGroupMembers,
    ManagePermissions,
    ManagePrices,
    ManageLimits,
    ManageStrategies,
    ManageRewrites,
    ManageProviders,
    ManageCredentials,
    ViewUsage,
    ViewBilling,
    ViewLogs,
    ViewLogBodies,
}

impl ManagementAction {
    pub const ALL: [Self; 19] = [
        Self::ViewConfiguration,
        Self::ManageConfiguration,
        Self::ManageKeys,
        Self::ManageMembers,
        Self::ManageUsers,
        Self::ManageOrganizations,
        Self::ManageGroups,
        Self::ManageGroupMembers,
        Self::ManagePermissions,
        Self::ManagePrices,
        Self::ManageLimits,
        Self::ManageStrategies,
        Self::ManageRewrites,
        Self::ManageProviders,
        Self::ManageCredentials,
        Self::ViewUsage,
        Self::ViewBilling,
        Self::ViewLogs,
        Self::ViewLogBodies,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Resources {
    /// Owned by the caller under the same personal or organization identity.
    Own,
    /// Owned by the organization bound to the caller.
    Organization,
    Organizations(Vec<String>),
    All,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct ManagementCondition {
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub users: Selector,
    pub actions: Vec<ManagementAction>,
    pub resources: Resources,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<String>>,
}

impl ManagementCondition {
    pub(super) fn matches(
        &self,
        caller: &Caller<'_>,
        action: ManagementAction,
        resource: &Resource<'_>,
    ) -> bool {
        let organization = caller.identity.organization_id.as_deref();
        self.actions.contains(&action)
            && allows(&self.ids, resource.id)
            && is_member(&self.scope, &self.users, caller)
            && match &self.resources {
                Resources::Own => {
                    resource.user == Some(caller.identity.user_id.as_str())
                        && resource.organization == organization
                }
                Resources::Organization => {
                    organization.is_some() && resource.organization == organization
                }
                Resources::Organizations(ids) => {
                    resource.organization.is_some_and(|id| contains(ids, id))
                }
                Resources::All => true,
            }
    }
}
