//! Native proxy endpoints for both hosts. The engine authorizes each dispatch.
mod errors;
mod mcp;
mod mount;
mod request;
mod routes;
mod services;

use crate::{Api, Authenticate, client_ip, oauth::OAuth, wire};
use axum::{
    body::HttpBody,
    extract::{FromRequestParts, Request, State, ws::WebSocketUpgrade},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use errors::Failure;
use gproxy::{
    Call, Connect, Gateway, Mount,
    config::{self, Manager},
    engine::execution::Entrance,
    protocol::{Operation, Transport},
    transport,
};
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;

const UNVERIFIED_BODY: u64 = 1 << 20;

impl Api {
    /// Standard paths with a host-supplied authenticator and default body limits.
    pub fn standard<A: Authenticate<Session: Gateway>>(auth: A) -> Self {
        Self::new(routes::router::<A::Session>(Limits(None)), auth)
    }

    /// Gateway keys and execution limits from the current configuration.
    /// The engine verifies the key and applies its account and policy.
    pub fn configured(manager: Manager) -> Self {
        let routes = routes::router::<config::Session>(Limits(Some(manager.clone())));
        Self(routes.route_layer(middleware::from_fn_with_state(manager, key_session)))
    }

    /// Mount supplementary CLI methods before applying the OAuth layer.
    pub fn with_services(
        self,
        manager: Manager,
        channels: Arc<gproxy::standard::Channels>,
    ) -> Self {
        Self(self.0.merge(services::router(manager, channels)))
    }

    /// Dispatch an HTTP request through the same routes and authentication as Server.
    pub async fn dispatch(&self, request: Request) -> Response {
        let Ok(response) = self.0.clone().oneshot(request).await;
        response
    }
}

// Keep query credentials confined to the proxy, never management.
async fn key_session(State(manager): State<Manager>, mut request: Request, next: Next) -> Response {
    let Some(key) = credential(request.headers(), request.uri().query()) else {
        return Failure::unauthenticated().response(routes::dialect(&request));
    };
    let bearer = request.headers().contains_key(header::AUTHORIZATION);
    let entrance = match request.extensions().get::<OAuth>().cloned() {
        Some(oauth) if bearer => oauth.entrance(key),
        _ => Entrance::Key(key),
    };
    if let Err(error) = admit(&manager, &entrance, request.body().size_hint().upper()).await {
        return error.response(routes::dialect(&request));
    }
    let mount = request.extensions().get::<Arc<Mount>>().cloned();
    let address = client_ip(&manager.snapshot().document.clients, &request);
    let session = manager.session(entrance).from_client(address).at(mount);
    request.extensions_mut().insert(Arc::new(session));
    next.run(request).await
}

/// The engine verifies every key, but only once it has the whole body.
async fn admit(manager: &Manager, entrance: &Entrance, size: Option<u64>) -> Result<(), Failure> {
    if size.is_none_or(|size| size > UNVERIFIED_BODY) {
        manager.admit(entrance).await?;
    }
    Ok(())
}

fn credential(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    let mut key = None;
    for name in ["authorization", "x-api-key", "x-goog-api-key", "api-key"] {
        for value in headers.get_all(name) {
            let value = value.to_str().ok()?;
            let value = if name == "authorization" {
                let (scheme, token) = value.split_once(' ')?;
                if !scheme.eq_ignore_ascii_case("bearer") {
                    return None;
                }
                token
            } else {
                value
            };
            if key.replace(value.trim().to_owned()).is_some() {
                return None;
            }
        }
    }
    if let Some(query) = query {
        for (name, value) in form_urlencoded::parse(query.as_bytes()) {
            if name == "key" && key.replace(value.into_owned()).is_some() {
                return None;
            }
        }
    }
    key.filter(|key| !key.is_empty())
}

#[derive(Clone)]
struct Limits(Option<Manager>);

impl Limits {
    fn current(&self) -> (usize, usize, Duration) {
        let read = |limits: &config::Execution| {
            (
                limits.document_limit.get() as usize,
                limits.upload_limit.get() as usize,
                Duration::from_secs(limits.deadline_secs.get().into()),
            )
        };
        match &self.0 {
            Some(manager) => read(&manager.snapshot().document.execution),
            None => read(&config::Execution::default()),
        }
    }
}

async fn dispatch<G: Gateway + Send + Sync>(
    gateway: Arc<G>,
    limits: Limits,
    operation: Option<Operation>,
    request: Request,
) -> Response {
    // Axum also matches HEAD on GET. A HEAD must never open a connection
    // or incur an upstream request.
    if request.method() == Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(operation) = operation else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match serve(&*gateway, limits, operation, request).await {
        Ok(response) => response,
        Err(error) => error.response(operation.dialect()),
    }
}

async fn serve<G: Gateway + Sync>(
    gateway: &G,
    limits: Limits,
    operation: Operation,
    request: Request,
) -> Result<Response, Failure> {
    let (mut parts, body) = request.into_parts();
    let mut route = request::route(operation, &parts)?;
    let ws = if operation.transport() == Transport::WebSocket {
        let ws = WebSocketUpgrade::from_request_parts(&mut parts, &())
            .await
            .map_err(|_| Failure::bad("expected a WebSocket upgrade"))?;
        Some(ws.max_message_size(limits.current().0))
    } else {
        None
    };
    let mut head = transport::Request {
        method: match ws {
            Some(_) => Method::GET,
            None => parts.method,
        },
        path: parts.uri.path().into(),
        query: parts.uri.query().map(str::to_owned),
        headers: parts.headers,
        body: (),
    };
    remove_connection_headers(&mut head.headers);
    if let header::Entry::Occupied(encoding) = head.headers.entry(header::CONTENT_ENCODING)
        && encoding.get() == "identity"
    {
        encoding.remove();
    }
    if let Some(ws) = ws {
        let connection = gateway
            .connect(Connect {
                route,
                handshake: head,
            })
            .await?;
        return wire::upgrade(ws, connection, |result| {
            if let Err(error) = result {
                tracing::debug!(%error, "WebSocket relay ended");
            }
        })
        .map_err(|_| Failure::bad("the selected WebSocket subprotocol was not offered"));
    }

    let body = request::body(&mut route, &head, body, &limits).await?;
    let request = transport::Request {
        method: head.method,
        path: head.path,
        query: head.query,
        headers: head.headers,
        body,
    };
    let reply = gateway.execute(Call { route, request }).await?.response;
    let mut response = Response::new(wire::outgoing(reply.body));
    *response.status_mut() = reply.status;
    *response.headers_mut() = reply.headers;
    remove_connection_headers(response.headers_mut());
    Ok(response)
}

/// The client and upstream connections negotiate their own framing.
fn remove_connection_headers(headers: &mut HeaderMap) {
    if let Some(value) = headers.remove(header::CONNECTION)
        && let Ok(names) = value.to_str()
    {
        for name in names.split(',') {
            headers.remove(name.trim());
        }
    }
    for name in [
        "keep-alive",
        "proxy-connection",
        "proxy-authorization",
        "proxy-authenticate",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "sec-websocket-key",
        "sec-websocket-extensions",
        "sec-websocket-version",
        "sec-websocket-accept",
    ] {
        headers.remove(name);
    }
}
