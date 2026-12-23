//! Both hosts expose these routes over HTTP. Tauri also dispatches them in process.
mod configuration;
use crate::{Authenticate, authenticated};
use axum::{
    Extension, Json, Router,
    extract::{FromRequestParts, Path, Query, Request},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use gpmux::{
    management::{
        ListProviders, Management as Session, ManagementError, Page, Provider,
        accounts::{
            self, AccountView, CreateOrganization, IssuedKey, ListKeys, ListOrganizations,
            RotatedKey, SignIn, TrialReport, TrialRequest,
        },
    },
    store::identity::{Key, KeySettings, Member, Organization, Role},
};
use std::{collections::HashMap, sync::Arc};
use tower::ServiceExt;

/// Selects one of the signed-in user's organizations for the account routes.
/// Requests without this header act for the personal account.
pub const ORGANIZATION_HEADER: &str = "gpmux-organization";

#[derive(Clone)]
pub struct Management(pub(crate) Router);

impl Management {
    pub fn new<A: Authenticate<Session: Session>>(auth: A) -> Self {
        let routes = Router::new().route("/admin/api/providers", get(providers::<A::Session>));
        Self(authenticated(routes, auth))
    }

    /// Also mount the account routes. The authenticator accepts interactive
    /// sign-ins only and rejects API keys and OAuth tokens.
    pub fn with_accounts<A: Authenticate<Session = SignIn>>(self, auth: A) -> Self {
        let routes = Self::account_routes();
        Self(self.0.merge(authenticated(routes, auth)))
    }

    /// One interactive authenticator for account and configuration routes.
    /// Construct SignIn with Manager::sign_in to follow configuration changes.
    pub fn configured<A: Authenticate<Session = SignIn>>(auth: A) -> Self {
        let routes = Self::account_routes().merge(configuration::routes());
        Self(authenticated(routes, auth))
    }

    fn account_routes() -> Router {
        Router::new()
            .route("/admin/api/account", get(account))
            .route("/admin/api/billing/stats", post(billing))
            .route("/admin/api/keys", get(keys).post(create_key))
            .route("/admin/api/keys/{id}", put(update_key).delete(revoke_key))
            .route("/admin/api/keys/{id}/rotate", post(rotate_key))
            .route(
                "/admin/api/organizations",
                get(organizations).post(create_organization),
            )
            .route("/admin/api/organizations/{id}/name", put(rename))
            .route("/admin/api/organizations/{id}/enabled", put(set_enabled))
            .route("/admin/api/organizations/{id}/members", get(members))
            .route(
                "/admin/api/organizations/{id}/members/{user_id}",
                put(set_member).delete(remove_member),
            )
            .route("/admin/api/policy/trial", post(trial))
    }

    /// Run the same authentication and handlers without opening a socket.
    pub async fn dispatch(&self, request: Request) -> Response {
        let Ok(response) = self.0.clone().oneshot(request).await;
        response
    }
}

struct Failure(ManagementError);

type Reply<T> = Result<Json<T>, Failure>;
type Done = Result<StatusCode, Failure>;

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

struct Selected(accounts::Session);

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

async fn account(Selected(session): Selected) -> Reply<AccountView> {
    Ok(Json(session.account().await?))
}

async fn keys(Selected(session): Selected, Query(query): Query<ListKeys>) -> Reply<Page<Key>> {
    Ok(Json(session.keys(query).await?))
}

async fn create_key(
    Selected(session): Selected,
    Json(settings): Json<KeySettings>,
) -> Reply<IssuedKey> {
    Ok(Json(session.create_key(settings).await?))
}

/// Administrators name the owner of another member's key with `?user_id=`.
type Owner = Query<HashMap<String, String>>;

fn owner(query: &Owner) -> Option<&str> {
    query.get("user_id").map(String::as_str)
}

// PUT replaces both restrictions. Only an explicit null may clear one.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    name: String,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    policy_id: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    expires_at_ms: Option<i64>,
}

async fn update_key(
    Selected(session): Selected,
    Path(id): Path<String>,
    query: Owner,
    Json(value): Json<Replacement>,
) -> Done {
    let settings = KeySettings {
        name: value.name,
        policy_id: value.policy_id,
        expires_at_ms: value.expires_at_ms,
    };
    session.update_key(&id, owner(&query), settings).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_key(Selected(session): Selected, Path(id): Path<String>, query: Owner) -> Done {
    session.revoke_key(&id, owner(&query)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn rotate_key(Selected(session): Selected, Path(id): Path<String>) -> Reply<RotatedKey> {
    Ok(Json(session.rotate_key(&id).await?))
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
) -> Done {
    session.create_organization(new).await?;
    Ok(StatusCode::CREATED)
}

async fn rename(
    Selected(session): Selected,
    Path(id): Path<String>,
    Json(name): Json<String>,
) -> Done {
    session.rename_organization(&id, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_enabled(
    Selected(session): Selected,
    Path(id): Path<String>,
    Json(enabled): Json<bool>,
) -> Done {
    session.set_organization_enabled(&id, enabled).await?;
    Ok(StatusCode::NO_CONTENT)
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
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_member(
    Selected(session): Selected,
    Path((id, user_id)): Path<(String, String)>,
) -> Done {
    session.remove_member(&id, &user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn trial(
    Selected(session): Selected,
    Json(request): Json<TrialRequest>,
) -> Reply<TrialReport> {
    Ok(Json(session.trial(request).await?))
}

async fn billing(
    Selected(session): Selected,
    Json(query): Json<accounts::BillingReport>,
) -> Reply<Vec<gpmux::store::ledger::Stats>> {
    Ok(Json(session.billing(query).await?))
}
