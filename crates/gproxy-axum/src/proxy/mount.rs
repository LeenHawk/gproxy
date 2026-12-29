//! `/{provider}/v1/...`: the same routes, served by one provider only.
use super::{routes, services};
use crate::Api;
use axum::{
    Router,
    extract::{Request, State},
    http::{Uri, uri::PathAndQuery},
    response::Response,
};
use gproxy::{Mount, config::Manager};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::sync::Arc;
use tower::ServiceExt;

impl Api {
    /// Accept the name or ID of a provider in front of every route. Call this
    /// last, because it has to see a request before the routes do.
    pub fn with_mounts(self, manager: Manager) -> Self {
        let routes = Router::new().fallback(forward);
        Self(routes.with_state((manager, self.0)))
    }
}

async fn forward(
    State((manager, routes)): State<(Manager, Router)>,
    mut request: Request,
) -> Response {
    if let Some((mount, uri)) = split(&manager, request.uri()) {
        *request.uri_mut() = uri;
        request.extensions_mut().insert(Arc::new(mount));
    }
    let Ok(response) = routes.oneshot(request).await;
    response
}

/// None unless a provider has the name and the rest is a path of the gateway.
fn split(manager: &Manager, uri: &Uri) -> Option<(Mount, Uri)> {
    let (name, _) = uri.path().strip_prefix('/')?.split_once('/')?;
    let rest = &uri.path()[name.len() + 1..];
    let service = services::PATHS.iter().any(|path| matches(path, rest));
    if !service && !routes::paths().any(|path| matches(path, rest)) {
        return None;
    }
    let name = percent_decode_str(name).decode_utf8().ok()?;
    let snapshot = manager.snapshot();
    let providers = || snapshot.document.providers.iter().filter(|p| p.enabled);
    let provider = providers()
        .find(|provider| provider.name == name)
        .or_else(|| providers().find(|provider| provider.id == name))?;
    let mut target = rest.to_owned();
    if service {
        let id = utf8_percent_encode(&provider.id, NON_ALPHANUMERIC);
        target = format!("/providers/{id}{rest}");
    }
    if let Some(query) = uri.query() {
        target = format!("{target}?{query}");
    }
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(PathAndQuery::try_from(target).ok()?);
    let mount = Mount::new(&provider.id, &provider.name);
    Some((mount, Uri::from_parts(parts).ok()?))
}

fn matches(pattern: &str, path: &str) -> bool {
    let mut segments = path.split('/');
    for expected in pattern.split('/') {
        let Some(segment) = segments.next() else {
            return false;
        };
        if expected.starts_with("{*") {
            return !segment.is_empty();
        }
        if segment != expected && (segment.is_empty() || !expected.starts_with('{')) {
            return false;
        }
    }
    segments.next().is_none()
}
