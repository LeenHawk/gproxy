use super::*;
use gyrcora::standard::{ProfileView, SaveProfile};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    post "/admin/api/operator/proxies" => save_proxy;
    post "/admin/api/operator/proxies/exits" => proxy_exits;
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
) -> Result<Created<Json<ProfileView>>, Failure> {
    user.authorize(Action::ManageConfiguration, None)?;
    user.authorize(Action::ManageCredentials, None)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    let input = body(input)?;
    crate::audit::object(&input.provider_id);
    Ok(Created(Json(channels.save_profile(input).await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct SaveProxy {
    url: String,
}

async fn save_proxy(
    State(op): State<Operator>,
    user: User,
    input: Body<SaveProxy>,
) -> Result<Created<Json<gyrcora::config::ProxyRef>>, Failure> {
    user.authorize(Action::ManageConfiguration, None)?;
    user.authorize(Action::ManageCredentials, None)?;
    Ok(Created(Json(
        op.credentials.save_proxy(&body(input)?.url).await?,
    )))
}

/// Sends requests through the proxy, so it takes the same grants as saving one.
async fn proxy_exits(
    State(op): State<Operator>,
    user: User,
    input: Body<gyrcora::config::ProbeProxy>,
) -> Reply<gyrcora::config::ProxyExits> {
    user.authorize(Action::ManageConfiguration, None)?;
    user.authorize(Action::ManageCredentials, None)?;
    let snapshot = op.manager.snapshot();
    let exits = snapshot.proxy_exits(&op.credentials, body(input)?).await?;
    Ok(Json(exits))
}
