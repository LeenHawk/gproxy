//! The CLI mounts these routes on HTTP. The desktop host calls them in process.
use crate::{Authenticate, authenticated};
use axum::{
    Extension, Json, Router,
    extract::{Query, Request},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use gpmux::management::{ListProviders, Management as Session, ManagementError};
use std::sync::Arc;
use tower::ServiceExt;

pub struct Management(pub(crate) Router);

impl Management {
    pub fn new<A: Authenticate<Session: Session>>(auth: A) -> Self {
        let routes = Router::new().route("/admin/api/providers", get(providers::<A::Session>));
        Self(authenticated(routes, auth))
    }

    /// Run the same authentication and handlers without opening a socket.
    pub async fn dispatch(&self, request: Request) -> Response {
        match self.0.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        }
    }
}

async fn providers<S: Session + Send + Sync + 'static>(
    Extension(session): Extension<Arc<S>>,
    Query(query): Query<ListProviders>,
) -> Response {
    match session.providers(query).await {
        Ok(page) => Json(page).into_response(),
        Err(error) => {
            let status = match error {
                ManagementError::Forbidden => StatusCode::FORBIDDEN,
                ManagementError::InvalidField { .. } => StatusCode::BAD_REQUEST,
                ManagementError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            };
            (status, Json(error)).into_response()
        }
    }
}
