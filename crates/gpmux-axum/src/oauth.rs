//! Downstream OAuth: the authorization server and bearer access to the proxy.
//! See `oauth.md` for the routes, scopes and limits.
mod routes;

use crate::{Api, operator::Operator};
use axum::{Extension, http::StatusCode};
use gpmux::{
    billing::policy::Ceiling,
    config::Manager,
    engine::execution::Entrance,
    oauth::{Client, Grant, GrantType, Issuer, IssuerError},
    protocol::OperationKind,
    store::{Store, identity::KEY_PREFIX},
};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::OnceCell;

/// Every proxy operation the user may perform.
const INFERENCE: &str = "inference";
/// Listing and reading models only.
const MODELS_READ: &str = "models.read";

const GRANTS: [GrantType; 3] = [
    GrantType::AuthorizationCode,
    GrantType::RefreshToken,
    GrantType::DeviceCode,
];

#[derive(Clone)]
pub struct OAuth(Arc<Inner>);

struct Inner {
    manager: Manager,
    operator: Operator,
    issuer: Arc<Issuer<Store>>,
    clients: Vec<Client>,
    ids: Arc<HashSet<String>>,
    saved: OnceCell<()>,
}

impl OAuth {
    /// `issuer` is the fixed public URL of `/v1`. No clients disables OAuth.
    pub fn new(
        manager: Manager,
        operator: Operator,
        issuer: String,
        clients: Vec<Client>,
    ) -> Result<Self, IssuerError> {
        let path = url::Url::parse(&issuer)
            .map_err(|_| IssuerError::server_error("invalid issuer URL"))?;
        if path.path().trim_end_matches('/') != "/v1" {
            return Err(IssuerError::server_error("the issuer path must be /v1"));
        }
        let mut ids = HashSet::new();
        for client in &clients {
            client.validate()?;
            if !ids.insert(client.id.clone()) {
                return Err(IssuerError::invalid_client_metadata("duplicate client id"));
            }
            if client
                .scopes
                .iter()
                .any(|scope| scope != INFERENCE && scope != MODELS_READ)
                || !client.resources.is_empty()
                || client.grant_types.iter().any(|g| !GRANTS.contains(g))
            {
                return Err(IssuerError::invalid_client_metadata(
                    "unsupported scope, resource or grant type",
                ));
            }
        }
        let base = issuer.trim_end_matches('/');
        let issuer = Issuer::new(
            base,
            &format!("{base}/oauth/device"),
            manager.store().clone(),
        )
        .map_err(|_| IssuerError::server_error("invalid issuer URL"))?;
        Ok(Self(Arc::new(Inner {
            manager,
            operator,
            issuer: Arc::new(issuer),
            clients,
            ids: Arc::new(ids),
            saved: OnceCell::new(),
        })))
    }

    /// Accept OAuth bearers beside gateway keys on `api`, and serve the
    /// authorization server routes.
    pub fn install(self, api: Api) -> Api {
        if self.0.clients.is_empty() {
            return api;
        }
        let routes = routes::router(self.clone());
        Api(api.0.layer(Extension(self)).merge(routes))
    }

    /// Store the configured registrations before the first use.
    async fn register(&self) -> Result<(), IssuerError> {
        self.0
            .saved
            .get_or_try_init(|| async {
                for client in &self.0.clients {
                    self.0.issuer.store().save_client(client).await?;
                }
                Ok(())
            })
            .await
            .map(|_| ())
    }

    /// Gateway keys carry a fixed prefix; any other bearer is an access token.
    /// The engine verifies either one, so it is not authenticated here.
    pub(crate) async fn entrance(&self, bearer: String) -> Result<Entrance, StatusCode> {
        if bearer.starts_with(KEY_PREFIX) {
            return Ok(Entrance::Key(bearer));
        }
        self.register()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let ids = self.0.ids.clone();
        Ok(Entrance::OAuth {
            issuer: self.0.issuer.clone(),
            token: bearer,
            resource: None,
            ceiling: Arc::new(move |grant| ceiling(&ids, grant)),
        })
    }
}

/// Only narrows the user's own permissions. Management is never granted.
fn ceiling(clients: &HashSet<String>, grant: &Grant) -> Option<Ceiling> {
    if !clients.contains(&grant.client_id) {
        return None;
    }
    let has = |name: &str| grant.scopes.iter().any(|scope| scope == name);
    let mut ceiling = Ceiling::default();
    if !has(INFERENCE) {
        if !has(MODELS_READ) {
            return None;
        }
        ceiling.when.operations = Some(
            [OperationKind::ListModels, OperationKind::GetModel]
                .map(|kind| kind.as_str().to_owned())
                .into(),
        );
    }
    Some(ceiling)
}
