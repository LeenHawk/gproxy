use super::{Limits, client_ip, credential, errors::Failure};
use crate::{Api, oauth::OAuth, wire};
use axum::{
    Extension, Router,
    body::{Body, HttpBody},
    extract::{Path, Request, State},
    http::header,
    response::Response,
    routing::any,
};
use gproxy::{
    config::Manager,
    convert::codec::collect,
    engine::execution::Entrance,
    mcp::{Mcp, McpRequest, Reply},
    protocol::Dialect,
    standard::Credentials,
    transport::{self, StreamError},
};
use std::sync::Arc;

#[derive(Clone)]
struct Endpoint {
    manager: Manager,
    mcp: Arc<Mcp>,
}

impl Api {
    /// The tools of the configured MCP servers. Call this before applying the
    /// OAuth layer.
    pub fn with_mcp(self, manager: Manager, credentials: Credentials) -> Self {
        let mcp = Arc::new(Mcp::new(manager.clone(), credentials));
        let routes = Router::new()
            .route("/connect/mcp", any(all))
            .route("/connect/mcp/{server}", any(one))
            .with_state(Endpoint { manager, mcp });
        Self(self.0.merge(routes))
    }
}

async fn all(
    State(endpoint): State<Endpoint>,
    oauth: Option<Extension<OAuth>>,
    request: Request,
) -> Response {
    endpoint.answer(oauth, None, request).await
}

async fn one(
    State(endpoint): State<Endpoint>,
    Path(server): Path<String>,
    oauth: Option<Extension<OAuth>>,
    request: Request,
) -> Response {
    endpoint.answer(oauth, Some(server), request).await
}

impl Endpoint {
    async fn answer(
        self,
        oauth: Option<Extension<OAuth>>,
        server: Option<String>,
        request: Request,
    ) -> Response {
        let Some(key) = credential(request.headers(), request.uri().query()) else {
            return Failure::unauthenticated().response(Dialect::OpenAi);
        };
        let bearer = request.headers().contains_key(header::AUTHORIZATION);
        let entrance = match oauth {
            Some(Extension(oauth)) if bearer => oauth.tools_entrance(key),
            _ => Entrance::Key(key),
        };
        match self.forward(&entrance, server, request).await {
            Ok(reply) => {
                let body = reply.body.map(|body| Body::from(body.to_string()));
                let mut response = Response::new(body.unwrap_or_default());
                *response.status_mut() = reply.status;
                *response.headers_mut() = reply.headers;
                response
            }
            Err(error) => error.response(Dialect::OpenAi),
        }
    }

    async fn forward(
        &self,
        entrance: &Entrance,
        server: Option<String>,
        request: Request,
    ) -> Result<Reply, Failure> {
        let client_ip = client_ip(&self.manager.snapshot().document.clients, &request);
        let (parts, body) = request.into_parts();
        let query = parts.uri.query();
        let servers = query.and_then(|query| {
            let mut pairs = form_urlencoded::parse(query.as_bytes());
            let (_, list) = pairs.find(|(name, _)| name == "servers")?;
            Some(list.split(',').map(|id| id.trim().to_owned()).collect())
        });
        super::admit(&self.manager, entrance, body.size_hint().upper()).await?;
        let (limit, _, deadline) = Limits(Some(self.manager.clone())).current();
        let body = tokio::time::timeout(deadline, collect(wire::incoming(body), limit))
            .await
            .map_err(|_| Failure::timeout())?
            .map_err(|error| match error {
                StreamError::Processing(_) => Failure::large(),
                _ => Failure::bad("could not read request body"),
            })?;
        let request = McpRequest {
            server,
            servers,
            client_ip,
            request: transport::Request {
                method: parts.method,
                path: parts.uri.path().to_owned(),
                query: query.map(str::to_owned),
                headers: parts.headers,
                body,
            },
        };
        Ok(self.mcp.serve(entrance, request).await?)
    }
}
