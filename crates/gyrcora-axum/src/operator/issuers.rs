//! The public documents of issuers that credentials have here. Vendors fetch
//! them without signing in.
use super::Operator;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use gyrcora::channel::builtin::Issuer;

impl Operator {
    fn issuers(&self) -> Router {
        let path = |file: &str| format!("{}/{{id}}/.well-known/{file}", Issuer::PATH);
        Router::new()
            .route(&path("openid-configuration"), get(configuration))
            .route(&path("jwks.json"), get(keys))
            .with_state(self.clone())
    }
}

impl crate::Api {
    /// Serve the issuers of credentials, which need no authentication.
    pub fn with_issuers(self, operator: &Operator) -> Self {
        Self(self.0.merge(operator.issuers()))
    }
}

async fn find(operator: &Operator, id: &str) -> Result<Issuer, Response> {
    match operator.credentials.issuer(id).await {
        Ok(Some(issuer)) => Ok(issuer),
        Ok(None) => Err(StatusCode::NOT_FOUND.into_response()),
        Err(error) => {
            tracing::error!(%error, "issuers cannot be read");
            Err(StatusCode::SERVICE_UNAVAILABLE.into_response())
        }
    }
}

const CACHE: (header::HeaderName, &str) = (header::CACHE_CONTROL, "public, max-age=60");

async fn configuration(State(operator): State<Operator>, Path(id): Path<String>) -> Response {
    match find(&operator, &id).await {
        Ok(issuer) => ([CACHE], Json(issuer.configuration())).into_response(),
        Err(refused) => refused,
    }
}

async fn keys(State(operator): State<Operator>, Path(id): Path<String>) -> Response {
    const JSON: (header::HeaderName, &str) = (header::CONTENT_TYPE, "application/json");
    match find(&operator, &id).await {
        Ok(issuer) => ([CACHE, JSON], issuer.jwks).into_response(),
        Err(refused) => refused,
    }
}
