use super::*;
use gyrcora::store::LogSelection;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    post "/admin/api/operator/logs/delete" => delete;
}

/// Exactly one of both.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "DeleteLogs", optional_fields = nullable))]
struct Selection {
    ids: Option<Vec<String>>,
    /// Everything that matches, on all pages.
    filter: Option<Filter>,
}

/// Requests in progress stay. Whoever sets the retention may delete as well.
async fn delete(
    State(operator): State<Operator>,
    user: User,
    request: Body<Selection>,
) -> Reply<u64> {
    user.authorize(Action::ViewLogs, None)?;
    user.authorize(Action::ManageConfiguration, None)?;
    let logs = operator.logs.as_ref().ok_or(ManagementError::Unavailable)?;
    let request = body(request)?;
    let selection = match (&request.ids, &request.filter) {
        (Some(ids), None) => LogSelection::Ids(ids),
        (None, Some(filter)) => LogSelection::Query(filter.query()?),
        _ => return Err(invalid("filter", "give either ids or a filter")),
    };
    let now_ms = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
    let deleted = logs.delete_records(selection, now_ms).await?;
    crate::audit::detail(deleted.to_string());
    Ok(Json(deleted))
}
