//! What the instance knows and allows about the clients of the proxy: their
//! address behind trusted proxies, and the web origins that may call it.
use crate::Api;
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use gyrcora::config::{ClientSettings, Manager};
use std::net::{IpAddr, SocketAddr};

/// None if the request did not arrive over a socket.
pub fn client_ip(settings: &ClientSettings, request: &Request) -> Option<IpAddr> {
    let ConnectInfo(peer) = request.extensions().get::<ConnectInfo<SocketAddr>>()?;
    Some(resolve(
        settings,
        peer.ip().to_canonical(),
        request.headers(),
    ))
}

/// Each proxy appends the address it saw, so the last one that is not a
/// trusted proxy itself is the client.
fn resolve(settings: &ClientSettings, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    if !settings.trusts(peer) {
        return peer;
    }
    let mut client = peer;
    let hops: Vec<_> = headers.get_all("x-forwarded-for").iter().collect();
    if hops.is_empty() {
        let real = headers.get("x-real-ip").and_then(|v| v.to_str().ok());
        return real.and_then(address).unwrap_or(peer);
    }
    for value in hops.into_iter().rev() {
        let Ok(value) = value.to_str() else { break };
        for hop in value.rsplit(',') {
            let Some(ip) = address(hop) else {
                return client;
            };
            client = ip;
            if !settings.trusts(ip) {
                return client;
            }
        }
    }
    client
}

fn address(value: &str) -> Option<IpAddr> {
    value
        .trim()
        .parse()
        .ok()
        .map(|ip: IpAddr| ip.to_canonical())
}

impl Api {
    /// Answer the web origins listed in the configuration. Apply this last,
    /// so that it covers every route. Management routes are never included.
    pub fn with_cors(self, manager: Manager) -> Self {
        Self(
            self.0
                .route_layer(middleware::from_fn_with_state(manager, cors)),
        )
    }
}

async fn cors(State(manager): State<Manager>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let Some(origin) = headers.get(header::ORIGIN).cloned() else {
        return next.run(request).await;
    };
    let snapshot = manager.snapshot();
    let clients = &snapshot.document.clients;
    let allowed = clients
        .cors_origins
        .iter()
        .any(|entry| entry.as_bytes() == origin.as_bytes());
    let preflight = request.method() == Method::OPTIONS
        && headers.contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    if !allowed && !preflight {
        return next.run(request).await;
    }
    let mut response = if preflight {
        let requested = requested(headers, &clients.forward_headers);
        let mut response = StatusCode::NO_CONTENT.into_response();
        if allowed {
            let headers = response.headers_mut();
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, DELETE"),
            );
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested);
        }
        response
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    if allowed {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    response
}

/// The requested headers that a client library sends or the instance forwards.
fn requested(headers: &HeaderMap, forwarded: &[String]) -> HeaderValue {
    const NAMES: [&str; 6] = [
        "authorization",
        "content-type",
        "x-api-key",
        "x-goog-api-key",
        "x-goog-api-client",
        "api-key",
    ];
    const PREFIXES: [&str; 5] = [
        "x-stainless-",
        "anthropic-",
        "openai-",
        "x-goog-upload-",
        "x-gyrcora-",
    ];
    let mut allowed: Vec<String> = NAMES.map(str::to_owned).into();
    for value in headers.get_all(header::ACCESS_CONTROL_REQUEST_HEADERS) {
        for name in value.to_str().unwrap_or_default().split(',') {
            let Ok(name) = name.trim().parse::<HeaderName>() else {
                continue;
            };
            let name = name.as_str();
            if (PREFIXES.iter().any(|prefix| name.starts_with(prefix))
                || forwarded.iter().any(|entry| entry == name))
                && !allowed.iter().any(|entry| entry == name)
            {
                allowed.push(name.to_owned());
            }
        }
    }
    HeaderValue::from_str(&allowed.join(", "))
        .unwrap_or_else(|_| HeaderValue::from_static("authorization, content-type"))
}
