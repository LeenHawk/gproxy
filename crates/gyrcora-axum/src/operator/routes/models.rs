//! The vendor's own model list. Reading it sends a request with the account.
use super::*;
use gyrcora::standard::VendorModels;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/profiles/{name}/credentials/{id}/models" => list;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "VendorModelsPage", optional_fields = nullable))]
struct Page {
    /// `next_cursor` of the previous page.
    cursor: Option<String>,
}

async fn list(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    Query(page): Query<Page>,
) -> Reply<VendorModels> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    let cursor = page.cursor.as_deref().filter(|cursor| !cursor.is_empty());
    Ok(Json(
        channels.models(&op.manager, &name, &id, cursor).await?,
    ))
}
