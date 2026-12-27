use super::*;
use gyrcora::store::{AuditEvent, AuditQuery};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/audit" => events;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AuditFilter", optional_fields = nullable))]
struct Events {
    user_id: Option<String>,
    operation: Option<String>,
    object: Option<String>,
    succeeded: Option<bool>,
    /// ID of the last event of the previous page.
    before: Option<i64>,
    limit: Option<u64>,
}

async fn events(
    State(operator): State<Operator>,
    user: User,
    Query(filter): Query<Events>,
) -> Reply<Vec<AuditEvent>> {
    user.authorize(Action::ViewLogs, None)?;
    let query = AuditQuery {
        user_id: filter.user_id.as_deref(),
        operation: filter.operation.as_deref(),
        object: filter.object.as_deref(),
        succeeded: filter.succeeded,
        before: filter.before,
        limit: limit(filter.limit),
    };
    Ok(Json(operator.manager.store().audit_events(query).await?))
}
