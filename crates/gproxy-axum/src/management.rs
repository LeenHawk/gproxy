//! Both hosts expose these routes over HTTP. Tauri also dispatches them in process.
pub(crate) mod activity;
mod configuration;
use crate::{
    Authenticate, authenticated,
    contract::{Created, routes},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, Request},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, NoContent, Response},
    routing::get,
};
use gproxy::{
    management::{
        ListProviders, Management as Session, ManagementError, Page, Provider,
        accounts::{
            self, AccountView, CreateOrganization, IssuedKey, KeySecret, ListKeys,
            ListOrganizations, SignIn,
        },
    },
    store::identity::{Key, KeyPrefix, KeySettings, Member, Organization, Role},
};
use std::sync::Arc;
use tower::ServiceExt;

/// Selects one of the signed-in user's organizations for the account routes.
/// Requests without this header act for the personal account.
pub const ORGANIZATION_HEADER: &str = "gproxy-organization";

/// A whole configuration carries every price and exceeds the 2 MB default of axum.
const MAX_CONFIGURATION: usize = 16 << 20;

#[derive(Clone)]
pub struct Management(pub(crate) Router);

impl Management {
    pub fn new<A: Authenticate<Session: Session>>(auth: A) -> Self {
        let routes = Router::new().route("/admin/api/providers", get(providers::<A::Session>));
        Self(authenticated(routes, auth))
    }

    /// Also mount the account routes. The authenticator accepts interactive
    /// sign-ins and keys that may manage, and rejects OAuth tokens.
    pub fn with_accounts<A: Authenticate<Session = SignIn>>(self, auth: A) -> Self {
        let routes = account_routes();
        Self(self.0.merge(authenticated(routes, auth)))
    }

    /// One interactive authenticator for account and configuration routes.
    /// Construct SignIn with Manager::sign_in to follow configuration changes.
    pub fn configured<A: Authenticate<Session = SignIn>>(auth: A) -> Self {
        let routes = account_routes()
            .merge(configuration::routes().layer(DefaultBodyLimit::max(MAX_CONFIGURATION)));
        Self(authenticated(routes, auth))
    }

    /// Run the same authentication and handlers without opening a socket.
    pub async fn dispatch(&self, request: Request) -> Response {
        let Ok(response) = self.0.clone().oneshot(request).await;
        response
    }
}

routes! {
    fn account_routes() -> Router;
    get "/admin/api/account" => account;
    post "/admin/api/billing/stats" => billing;
    get "/admin/api/keys" => keys;
    post "/admin/api/keys" => create_key;
    put "/admin/api/keys/{id}" => update_key;
    delete "/admin/api/keys/{id}" => revoke_key;
    post "/admin/api/keys/{id}/rotate" => rotate_key;
    post "/admin/api/keys/{id}/secret" => key_secret;
    get "/admin/api/organizations" => organizations;
    post "/admin/api/organizations" => create_organization;
    delete "/admin/api/organizations/{id}" => delete_organization;
    put "/admin/api/organizations/{id}/name" => rename;
    put "/admin/api/organizations/{id}/enabled" => set_enabled;
    get "/admin/api/organizations/{id}/members" => members;
    put "/admin/api/organizations/{id}/members/{user_id}" => set_member;
    delete "/admin/api/organizations/{id}/members/{user_id}" => remove_member;
}

struct Failure(ManagementError);

type Reply<T> = Result<Json<T>, Failure>;
type Done = Result<NoContent, Failure>;

impl From<ManagementError> for Failure {
    fn from(error: ManagementError) -> Self {
        Self(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self.0 {
            ManagementError::Forbidden => StatusCode::FORBIDDEN,
            ManagementError::NotFound => StatusCode::NOT_FOUND,
            ManagementError::Conflict { .. } => StatusCode::CONFLICT,
            ManagementError::InvalidField { .. } => StatusCode::BAD_REQUEST,
            ManagementError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        (status, Json(self.0)).into_response()
    }
}

async fn providers<S: Session + Send + Sync + 'static>(
    Extension(session): Extension<Arc<S>>,
    Query(query): Query<ListProviders>,
) -> Reply<Page<Provider>> {
    Ok(Json(session.providers(query).await?))
}

pub(crate) struct Selected(pub(crate) accounts::Session);

impl<S: Send + Sync> FromRequestParts<S> for Selected {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        let Extension(user) = Extension::<Arc<SignIn>>::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let organization = parts
            .headers
            .get(ORGANIZATION_HEADER)
            .map(|id| id.to_str().map(str::to_owned))
            .transpose()
            .map_err(|_| StatusCode::BAD_REQUEST.into_response())?;
        let session = user.select(organization).await;
        session
            .map(Self)
            .map_err(|error| Failure(error).into_response())
    }
}

#[cfg(feature = "ts")]
impl crate::contract::Extract for Selected {
    fn describe(endpoint: &mut crate::contract::Endpoint) {
        endpoint.organization = true;
    }
}

#[cfg(feature = "ts")]
pub(crate) fn describe_all(contract: &mut crate::contract::Contract) {
    describe(contract);
    configuration::describe(contract);
    activity::describe(contract);
}

async fn account(Selected(session): Selected) -> Reply<AccountView> {
    Ok(Json(session.account().await?))
}

async fn keys(Selected(session): Selected, Query(query): Query<ListKeys>) -> Reply<Page<Key>> {
    Ok(Json(session.keys(query).await?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CreateKey", optional_fields = nullable))]
struct NewKey {
    name: String,
    prefix: Option<KeyPrefix>,
    policy_id: Option<String>,
    expires_at_ms: Option<i64>,
}

async fn create_key(Selected(session): Selected, Json(key): Json<NewKey>) -> Reply<IssuedKey> {
    let settings = KeySettings {
        name: key.name,
        policy_id: key.policy_id,
        expires_at_ms: key.expires_at_ms,
    };
    let prefix = key.prefix.unwrap_or_default();
    let issued = session.create_key(prefix, settings).await?;
    crate::audit::object(&issued.key.id);
    Ok(Json(issued))
}

#[derive(serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "KeyOwner", optional_fields = nullable))]
struct Owner {
    /// Administrators name the owner of another member's key.
    user_id: Option<String>,
}

// PUT replaces both restrictions. Only an explicit null may clear one.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ReplaceKey"))]
pub(crate) struct Replacement {
    name: String,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    policy_id: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    expires_at_ms: Option<i64>,
}

impl From<Replacement> for KeySettings {
    fn from(value: Replacement) -> Self {
        Self {
            name: value.name,
            policy_id: value.policy_id,
            expires_at_ms: value.expires_at_ms,
        }
    }
}

async fn update_key(
    Selected(session): Selected,
    Path(id): Path<String>,
    Query(owner): Query<Owner>,
    Json(value): Json<Replacement>,
) -> Done {
    session
        .update_key(&id, owner.user_id.as_deref(), value.into())
        .await?;
    Ok(NoContent)
}

async fn revoke_key(
    Selected(session): Selected,
    Path(id): Path<String>,
    Query(owner): Query<Owner>,
) -> Done {
    session.revoke_key(&id, owner.user_id.as_deref()).await?;
    Ok(NoContent)
}

async fn rotate_key(Selected(session): Selected, Path(id): Path<String>) -> Reply<KeySecret> {
    Ok(Json(session.rotate_key(&id).await?))
}

async fn key_secret(Selected(session): Selected, Path(id): Path<String>) -> Reply<KeySecret> {
    Ok(Json(session.key_secret(&id).await?))
}

async fn organizations(
    Selected(session): Selected,
    Query(query): Query<ListOrganizations>,
) -> Reply<Page<Organization>> {
    Ok(Json(session.organizations(query).await?))
}

async fn create_organization(
    Selected(session): Selected,
    Json(new): Json<CreateOrganization>,
) -> Result<Created<()>, Failure> {
    crate::audit::object(&new.id);
    session.create_organization(new).await?;
    Ok(Created(()))
}

async fn delete_organization(Selected(session): Selected, Path(id): Path<String>) -> Done {
    session.delete_organization(&id).await?;
    Ok(NoContent)
}

async fn rename(
    Selected(session): Selected,
    Path(id): Path<String>,
    Json(name): Json<String>,
) -> Done {
    session.rename_organization(&id, &name).await?;
    Ok(NoContent)
}

async fn set_enabled(
    Selected(session): Selected,
    Path(id): Path<String>,
    Json(enabled): Json<bool>,
) -> Done {
    session.set_organization_enabled(&id, enabled).await?;
    Ok(NoContent)
}

async fn members(Selected(session): Selected, Path(id): Path<String>) -> Reply<Vec<Member>> {
    Ok(Json(session.members(&id).await?))
}

async fn set_member(
    Selected(session): Selected,
    Path((id, user_id)): Path<(String, String)>,
    Json(role): Json<Role>,
) -> Done {
    session.set_member(&id, &user_id, role).await?;
    Ok(NoContent)
}

async fn remove_member(
    Selected(session): Selected,
    Path((id, user_id)): Path<(String, String)>,
) -> Done {
    session.remove_member(&id, &user_id).await?;
    Ok(NoContent)
}

async fn billing(
    Selected(session): Selected,
    Json(query): Json<accounts::BillingReport>,
) -> Reply<Vec<gproxy::store::ledger::Stats>> {
    Ok(Json(session.billing(query).await?))
}
