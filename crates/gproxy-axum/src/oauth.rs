//! Downstream OAuth: the authorization server and bearer access to the proxy.
//! See `oauth.md` for the routes, scopes and limits.
mod routes;

use crate::{Api, operator::Operator};
use axum::Extension;
use gproxy::{
    billing::policy::Ceiling,
    config::Manager,
    engine::execution::Entrance,
    oauth::{Client, Grant, GrantType, Issuer, IssuerError},
    protocol::OperationKind,
    store::{Store, identity::KeyPrefix},
};
use std::{collections::HashSet, sync::Arc};

/// Every proxy operation the user may perform.
pub const INFERENCE: &str = "inference";
/// Listing and reading models only.
pub const MODELS_READ: &str = "models.read";
/// The tools of MCP servers.
pub const MCP: &str = "mcp";

const ACCESS_TOKEN_LEN: usize = 43;

pub const GRANTS: [GrantType; 3] = [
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
}

/// What this gateway supports, for clients from any source.
pub fn check(client: &Client) -> Result<(), IssuerError> {
    client.validate()?;
    if client
        .scopes
        .iter()
        .any(|scope| ![INFERENCE, MODELS_READ, MCP].contains(&scope.as_str()))
        || !client.resources.is_empty()
        || client.grant_types.iter().any(|g| !GRANTS.contains(g))
    {
        return Err(IssuerError::invalid_client_metadata(
            "unsupported scope, resource or grant type",
        ));
    }
    Ok(())
}

impl OAuth {
    /// `issuer` is the fixed public URL of `/v1`. Clients are read from the
    /// store on every use.
    pub fn new(manager: Manager, operator: Operator, issuer: String) -> Result<Self, IssuerError> {
        let path = url::Url::parse(&issuer)
            .map_err(|_| IssuerError::server_error("invalid issuer URL"))?;
        if path.path().trim_end_matches('/') != "/v1" {
            return Err(IssuerError::server_error("the issuer path must be /v1"));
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
        })))
    }

    pub fn issuer(&self) -> String {
        self.0.issuer.metadata().issuer
    }

    /// Import the clients of a host file. An ID that was imported before is
    /// skipped, even if the client was changed or deleted since.
    pub async fn seed(&self, clients: &[Client]) -> Result<(), IssuerError> {
        let mut ids = HashSet::new();
        for client in clients {
            check(client)?;
            if !ids.insert(&client.id) {
                return Err(IssuerError::invalid_client_metadata("duplicate client id"));
            }
        }
        self.0.manager.store().seed_clients(clients).await
    }

    /// Accept OAuth bearers beside gateway keys on `api`, and serve the
    /// authorization server routes while any client is enabled.
    pub fn install(self, api: Api) -> Api {
        let routes = routes::router(self.clone());
        Api(api.0.layer(Extension(self)).merge(routes))
    }

    /// Newly issued gateway keys carry a fixed prefix. The engine checks
    /// other bearer tokens against OAuth first, then imported key digests.
    pub(crate) fn entrance(&self, bearer: String) -> Entrance {
        self.entrance_for(bearer, ceiling)
    }

    /// The entrance to MCP servers, which only the scope for them opens.
    pub(crate) fn tools_entrance(&self, bearer: String) -> Entrance {
        self.entrance_for(bearer, |grant| {
            let tools = grant.scopes.iter().any(|scope| scope == MCP);
            tools.then(Ceiling::default)
        })
    }

    fn entrance_for(
        &self,
        bearer: String,
        ceiling: impl Fn(&Grant) -> Option<Ceiling> + Send + Sync + 'static,
    ) -> Entrance {
        // An access token has no prefix, but can begin with the same characters.
        if KeyPrefix::of(&bearer).is_some() && bearer.len() > ACCESS_TOKEN_LEN {
            return Entrance::Key(bearer);
        }
        Entrance::OAuth {
            issuer: self.0.issuer.clone(),
            token: bearer,
            resource: None,
            ceiling: {
                let manager = self.0.manager.clone();
                Arc::new(move |grant| {
                    let user = grant.user_id.as_deref();
                    let allowed = user.is_none_or(|user| allows(&manager, user, &grant.client_id));
                    allowed.then(|| ceiling(grant))?
                })
            },
        }
    }
}

/// Checked on approval and on every use, because the lists can change.
fn allows(manager: &Manager, user: &str, client: &str) -> bool {
    let snapshot = manager.snapshot();
    snapshot.document.clients.oauth_clients.allows(user, client)
}

/// Only narrows the user's own permissions. Management is never granted.
fn ceiling(grant: &Grant) -> Option<Ceiling> {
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
