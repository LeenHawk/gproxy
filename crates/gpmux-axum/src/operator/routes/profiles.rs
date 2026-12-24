use super::*;
use gpmux::standard::{ProfileView, SaveProfile};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/profiles" => list;
    post "/admin/api/operator/profiles" => save;
}

async fn list(State(op): State<Operator>, user: User) -> Reply<Vec<ProfileView>> {
    user.authorize(Action::ManageCredentials, None)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(channels.profiles().await?))
}

/// Creating a new destination for credentials requires both grants. The
/// opaque reference is inert until a provider selects it on publication.
async fn save(
    State(op): State<Operator>,
    user: User,
    input: Body<SaveProfile>,
) -> Result<(StatusCode, Json<ProfileView>), Failure> {
    user.authorize(Action::ManageConfiguration, None)?;
    user.authorize(Action::ManageCredentials, None)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok((
        StatusCode::CREATED,
        Json(channels.save_profile(body(input)?).await?),
    ))
}
