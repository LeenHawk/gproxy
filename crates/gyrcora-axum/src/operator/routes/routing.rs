//! How a provider draft serves each client operation.
use super::*;
use gyrcora::config::{OperationRouteRow, Provider};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    post "/admin/api/operator/routing" => table;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OperationRouting", optional_fields = nullable))]
struct Draft {
    provider: Provider,
    /// An upstream model name. Omit to preview the channel without a model.
    model: Option<String>,
}

async fn table(
    State(op): State<Operator>,
    user: User,
    input: Body<Draft>,
) -> Reply<Vec<OperationRouteRow>> {
    user.authorize(Action::ManageCredentials, None)?;
    let draft = body(input)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    let model = draft.model.as_deref().filter(|model| !model.is_empty());
    Ok(Json(
        channels
            .operation_routes(&op.manager, draft.provider, model)
            .await?,
    ))
}
