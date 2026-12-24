//! Supplementary vendor CLI routes behind the same authentication as model
//! calls. The engine authorizes the caller again for the chosen provider.
use super::{Limits, credential, errors::Failure, remove_connection_headers};
use crate::{oauth::OAuth, wire};
use axum::{
    Extension, Router,
    extract::{Path, Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use gpmux::{
    config::Manager,
    convert::codec::collect,
    engine::execution::Entrance,
    protocol::Dialect,
    standard::Channels,
    transport::{self, Body, StreamError},
};
use std::sync::Arc;

#[derive(Clone)]
struct Services {
    manager: Manager,
    channels: Arc<Channels>,
}

pub(super) fn router(manager: Manager, channels: Arc<Channels>) -> Router {
    Router::new()
        .route("/providers/{provider}/{*path}", any(scoped))
        .route("/api/{*path}", any(unscoped))
        .route("/backend-api/{*path}", any(unscoped))
        .route("/codex/{*path}", any(unscoped))
        .route("/ps/{*path}", any(unscoped))
        .route("/mcp-registry/v0/servers", any(unscoped))
        .route("/v1/mcp_servers", any(unscoped))
        .route("/v1/user-auth-credential/whoami", any(unscoped))
        .with_state(Services { manager, channels })
}

async fn unscoped(
    State(services): State<Services>,
    oauth: Option<Extension<OAuth>>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    services.answer(oauth, None, path, request).await
}

async fn scoped(
    State(services): State<Services>,
    Path((provider, _)): Path<(String, String)>,
    oauth: Option<Extension<OAuth>>,
    request: Request,
) -> Response {
    // The vendor path keeps its original encoding.
    let path = request.uri().path().splitn(4, '/').nth(3);
    let path = format!("/{}", path.unwrap_or_default());
    services.answer(oauth, Some(provider), path, request).await
}

impl Services {
    async fn answer(
        self,
        oauth: Option<Extension<OAuth>>,
        provider: Option<String>,
        path: String,
        request: Request,
    ) -> Response {
        if request.method() == Method::HEAD {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let Some(key) = credential(request.headers(), request.uri().query()) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let bearer = request.headers().contains_key(header::AUTHORIZATION);
        let entrance = match oauth {
            Some(Extension(oauth)) if bearer => match oauth.entrance(key).await {
                Ok(entrance) => entrance,
                Err(status) => return status.into_response(),
            },
            _ => Entrance::Key(key),
        };
        match self
            .forward(&entrance, provider.as_deref(), path, request)
            .await
        {
            Ok(response) => response,
            Err(error) => error.response(Dialect::OpenAi),
        }
    }

    async fn forward(
        &self,
        entrance: &Entrance,
        provider: Option<&str>,
        path: String,
        request: Request,
    ) -> Result<Response, Failure> {
        let (parts, body) = request.into_parts();
        let (limit, deadline) = Limits(Some(self.manager.clone())).current();
        let body = tokio::time::timeout(deadline, collect(wire::incoming(body), limit))
            .await
            .map_err(|_| Failure::timeout())?
            .map_err(|error| match error {
                StreamError::Processing(_) => Failure::large(),
                _ => Failure::bad("could not read request body"),
            })?;
        let mut headers = parts.headers;
        remove_connection_headers(&mut headers);
        let request = transport::Request {
            method: parts.method,
            path,
            query: parts.uri.query().map(str::to_owned),
            headers,
            body: Body::Complete(body),
        };
        let reply = self
            .channels
            .serve(&self.manager, entrance, provider, request)
            .await?;
        let mut response = Response::new(wire::outgoing(reply.body));
        *response.status_mut() = reply.status;
        *response.headers_mut() = reply.headers;
        Ok(response)
    }
}
