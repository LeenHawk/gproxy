//! HTTP adapters shared by the CLI and Tauri hosts.
#![forbid(unsafe_code)]

mod management;
pub mod wire;

pub use management::Management;
pub use tokio::net::TcpListener as Listener;

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
};
use gpmux::api::Gateway;
use std::{future::Future, io, net::SocketAddr, sync::Arc};

/// Each surface supplies its own authenticator. Loopback grants no privileges.
pub trait Authenticate: Send + Sync + 'static {
    type Session: Send + Sync + 'static;

    fn authenticate(
        &self,
        headers: &HeaderMap,
    ) -> impl Future<Output = Result<Self::Session, AccessError>> + Send;
}

pub enum AccessError {
    Unauthenticated,
    Forbidden,
    Unavailable,
}

fn authenticated<A: Authenticate>(routes: Router, auth: A) -> Router {
    routes.route_layer(middleware::from_fn_with_state(
        Arc::new(auth),
        authorize::<A>,
    ))
}

async fn authorize<A: Authenticate>(
    State(auth): State<Arc<A>>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let session = auth
        .authenticate(request.headers())
        .await
        .map_err(|error| match error {
            AccessError::Unauthenticated => StatusCode::UNAUTHORIZED,
            AccessError::Forbidden => StatusCode::FORBIDDEN,
            AccessError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        })?;
    request.extensions_mut().insert(Arc::new(session));
    Ok(next.run(request).await)
}

/// Proxy handlers receive the authenticated gateway as an Axum extension.
pub struct Api(Router);

impl Api {
    pub fn new<A: Authenticate<Session: Gateway>>(routes: Router, auth: A) -> Self {
        Self(authenticated(routes, auth))
    }
}

pub struct Server {
    listener: Listener,
    router: Router,
}

impl Server {
    pub fn new(listener: Listener, api: Api) -> Self {
        Self {
            listener,
            router: api.0,
        }
    }

    /// The CLI explicitly mounts management on the proxy listener.
    pub fn with_management(mut self, management: Management) -> Self {
        self.router = self.router.merge(management.0);
        self
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        axum::serve(self.listener, self.router)
            .with_graceful_shutdown(shutdown)
            .await
    }
}
