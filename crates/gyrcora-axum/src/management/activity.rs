//! What users see of their own requests and the applications they authorized.
use super::{Done, Failure, Path, Query, Reply, Router, Selected};
use crate::{contract::routes, operator::Operator};
use axum::{Json, extract::State, response::NoContent};
use gyrcora::{
    management::ManagementError,
    observability::{Exchange, Outcome, Record},
    store::{LogQuery, identity::Authorization},
};
use serde::{Deserialize, Serialize};

routes! {
    pub(crate) fn routes() -> Router<Operator>;
    get "/admin/api/account/requests" => requests;
    get "/admin/api/account/authorizations" => authorizations;
    delete "/admin/api/account/authorizations/{id}" => revoke;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OwnRequestFilter", optional_fields = nullable))]
struct Filter {
    model: Option<String>,
    key_id: Option<String>,
    outcome: Option<Outcome>,
    from_ms: Option<i64>,
    until_ms: Option<i64>,
    before_ms: Option<i64>,
    before_id: Option<String>,
    limit: Option<u64>,
}

/// Nothing about how the gateway served the request.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct OwnRequest {
    id: String,
    started_at_ms: i64,
    first_output_at_ms: Option<i64>,
    ended_at_ms: Option<i64>,
    operation: Option<String>,
    model: Option<String>,
    key_id: Option<String>,
    outcome: Outcome,
    status: Option<u16>,
}

impl From<Record> for OwnRequest {
    fn from(record: Record) -> Self {
        Self {
            status: match &record.exchange {
                Exchange::Http(http) => http.status,
                Exchange::WebSocket { handshake, .. } => handshake.status,
                Exchange::Turn { .. } => None,
            },
            id: record.id,
            started_at_ms: record.started_at_ms,
            first_output_at_ms: record.timing.first_output_at_ms,
            ended_at_ms: record.ended_at_ms,
            operation: record.operation,
            model: record.model,
            key_id: record.identity.key_id,
            outcome: record.outcome,
        }
    }
}

async fn requests(
    State(operator): State<Operator>,
    Selected(session): Selected,
    Query(filter): Query<Filter>,
) -> Reply<Vec<OwnRequest>> {
    let access = session.own_requests()?;
    let logs = operator.logs().ok_or(ManagementError::Unavailable)?;
    let before = filter.before_ms.zip(filter.before_id.as_deref());
    if before.is_none() && (filter.before_ms.is_some() || filter.before_id.is_some()) {
        return Err(Failure(ManagementError::InvalidField {
            field: "before".into(),
            reason: "give both before_ms and before_id".into(),
        }));
    }
    let query = LogQuery {
        model: filter.model.as_deref(),
        key_id: filter.key_id.as_deref(),
        outcome: filter.outcome,
        from_ms: filter.from_ms,
        until_ms: filter.until_ms,
        before,
        limit: filter.limit.unwrap_or(100).clamp(1, 500),
        ..Default::default()
    };
    let entries = logs
        .records(access, query)
        .await
        .map_err(ManagementError::from)?;
    Ok(Json(
        entries
            .into_iter()
            .map(|entry| entry.record.into())
            .collect(),
    ))
}

async fn authorizations(Selected(session): Selected) -> Reply<Vec<Authorization>> {
    Ok(Json(session.authorizations().await?))
}

async fn revoke(Selected(session): Selected, Path(id): Path<String>) -> Done {
    let client_id = session.revoke_authorization(&id).await?;
    crate::audit::detail(client_id);
    Ok(NoContent)
}
