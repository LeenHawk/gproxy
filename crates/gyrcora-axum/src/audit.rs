//! One layer records every changing request of a router, after its handler
//! answered. Request bodies, query strings and secrets are never recorded.
use crate::{
    Authenticate, clients::client_ip, management::ORGANIZATION_HEADER, operator::Operator,
};
use axum::{
    Router,
    extract::{MatchedPath, RawPathParams, Request, State},
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use gyrcora::store::AuditEvent;
use std::{cell::RefCell, time::UNIX_EPOCH};

const PREFIX: &str = "/admin/api";
/// They change nothing.
const UNRECORDED: [&str; 8] = [
    "/admin/api/billing/stats",
    "/admin/api/config/preview",
    "/admin/api/config/refresh",
    "/admin/api/operator/maintenance/check",
    "/admin/api/operator/import/preview",
    "/admin/api/operator/mcp/tools",
    "/admin/api/operator/routing",
    "/admin/api/operator/profiles/{name}/credentials/{id}/quota",
];
/// Failed attempts count here although nobody is signed in.
const SIGN_IN: [&str; 2] = ["/admin/api/operator/login", "/admin/api/operator/setup"];

/// What a handler adds to the event of its request.
#[derive(Default)]
struct Note {
    user: Option<String>,
    object: Option<String>,
    detail: Option<String>,
}

tokio::task_local! {
    static NOTE: RefCell<Note>;
}

fn note(change: impl FnOnce(&mut Note)) {
    let _ = NOTE.try_with(|note| change(&mut note.borrow_mut()));
}

pub(crate) fn user(id: &str) {
    note(|note| note.user = Some(id.to_owned()));
}

/// The path does not name what a request creates.
pub(crate) fn object(id: &str) {
    note(|note| note.object = Some(id.to_owned()));
}

pub(crate) fn detail(text: String) {
    note(|note| note.detail = Some(text).filter(|text| !text.is_empty()));
}

pub(crate) fn recorded(routes: Router, operator: Operator) -> Router {
    routes.route_layer(middleware::from_fn_with_state(operator, record))
}

async fn record(
    State(operator): State<Operator>,
    path: MatchedPath,
    parameters: RawPathParams,
    request: Request,
    next: Next,
) -> Response {
    let path = path.as_str();
    if matches!(*request.method(), Method::GET | Method::HEAD) || UNRECORDED.contains(&path) {
        return next.run(request).await;
    }
    // Resolved first, because the request can end its own session.
    let (user_id, key_id) = match operator.authenticate(request.headers()).await {
        Ok(sign_in) => {
            let (user, key) = sign_in.actor();
            (Some(user.to_owned()), key.map(str::to_owned))
        }
        Err(_) if SIGN_IN.contains(&path) => (None, None),
        Err(_) => return next.run(request).await,
    };
    let parameters: Vec<_> = parameters.iter().map(|(_, value)| value).collect();
    let mut event = AuditEvent {
        id: 0,
        at_ms: UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64,
        user_id,
        key_id,
        organization_id: request
            .headers()
            .get(ORGANIZATION_HEADER)
            .and_then(|id| id.to_str().ok())
            .map(str::to_owned),
        client_ip: client_ip(&operator.settings(), &request).map(|ip| ip.to_string()),
        operation: format!(
            "{} {}",
            request.method(),
            path.strip_prefix(PREFIX).unwrap_or(path)
        ),
        object: (!parameters.is_empty()).then(|| parameters.join("/")),
        detail: None,
        status: 0,
    };
    // A client that leaves early must not leave an unrecorded change behind.
    let recorded = tokio::spawn(NOTE.scope(RefCell::default(), async move {
        let response = next.run(request).await;
        let note = NOTE.with(RefCell::take);
        event.user_id = event.user_id.or(note.user);
        event.object = match (event.object, note.object) {
            (Some(path), Some(id)) => Some(format!("{path}/{id}")),
            (path, id) => path.or(id),
        };
        event.detail = note.detail;
        event.status = response.status().as_u16().into();
        if let Err(error) = operator.store().add_audit_event(event).await {
            tracing::error!(%error, "a change could not be added to the audit log");
        }
        response
    }));
    recorded
        .await
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
