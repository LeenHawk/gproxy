//! HTTP adapters shared by the CLI and Tauri hosts.
#![forbid(unsafe_code)]

mod audit;
mod clients;
mod console;
#[cfg_attr(not(feature = "ts"), doc(hidden))]
pub mod contract;
mod management;
mod proxy;
pub mod wire;

pub use clients::client_ip;
pub use console::{ConsoleRequest, ConsoleResponse, CustomConsole};
pub use management::{Management, ORGANIZATION_HEADER};
pub use tokio::net::TcpListener as Listener;

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::get,
    serve::ListenerExt,
};
use gproxy::api::Gateway;
use std::{future::Future, io, net::SocketAddr, sync::Arc};
use tower_http::decompression::RequestDecompressionLayer;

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
#[derive(Clone)]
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
    /// Both hosts mount the independently authenticated routers on one listener.
    /// Request bodies may be compressed. Body limits count the decoded bytes.
    pub fn new(listener: Listener, api: Api, management: Management) -> Self {
        let decoded = RequestDecompressionLayer::new().pass_through_unaccepted(true);
        Self {
            listener,
            router: api.0.merge(management.0).layer(decoded),
        }
    }

    /// Adds `/healthz` and `/readyz`. They need no credential and say nothing
    /// beyond the status code.
    pub fn with_health<F>(mut self, ready: impl Fn() -> F + Clone + Send + Sync + 'static) -> Self
    where
        F: Future<Output = bool> + Send + 'static,
    {
        let ready = move || {
            let check = ready();
            async move {
                if check.await {
                    StatusCode::OK
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                }
            }
        };
        self.router = self
            .router
            .route("/healthz", get(|| async { StatusCode::OK }))
            .route("/readyz", get(ready));
        self
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let service = self
            .router
            .into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(self.listener, service)
            .with_graceful_shutdown(shutdown)
            .await
    }

    /// Serve on what `wrap` makes of the listener, such as one for TLS.
    pub async fn serve_on<L: axum::serve::Listener<Addr = SocketAddr>>(
        self,
        wrap: impl FnOnce(Listener) -> io::Result<L>,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let service = self
            .router
            .into_make_service_with_connect_info::<SocketAddr>();
        // Axum passes on the peer address of its own listener types only.
        let listener = wrap(self.listener)?.tap_io(|_| {});
        axum::serve(listener, service)
            .with_graceful_shutdown(shutdown)
            .await
    }
}

pub mod oauth;
pub mod operator;
