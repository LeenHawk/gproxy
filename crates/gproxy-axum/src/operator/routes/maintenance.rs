//! The version of the gateway, its update and restart, and announcements.
use super::{super::maintenance as host, Action, Body, Done, Failure, Reply, User, body, invalid};
use crate::{contract::routes, operator::Operator};
use axum::{Json, Router, extract::State, response::NoContent};
use gproxy::management::ManagementError;
use host::{Announcement, Build, Maintenance, MaintenanceState, UpdateChannel, UpdateOffer};
use serde::Deserialize;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/build" => build;
    get "/admin/api/operator/maintenance" => state;
    post "/admin/api/operator/maintenance/check" => check;
    post "/admin/api/operator/maintenance/install" => install;
    post "/admin/api/operator/maintenance/rollback" => rollback;
    post "/admin/api/operator/maintenance/restart" => restart;
    post "/admin/api/operator/maintenance/master-key" => rotate_master_key;
    get "/admin/api/operator/announcements" => announcements;
}

fn current(operator: &Operator) -> MaintenanceState {
    match &operator.maintenance {
        Some(hook) => hook.state(),
        None => host::unmanaged(),
    }
}

fn hook(operator: &Operator) -> Result<&dyn Maintenance, Failure> {
    operator
        .maintenance
        .as_deref()
        .ok_or(Failure(ManagementError::Unavailable))
}

fn refused(reason: String) -> Failure {
    Failure(ManagementError::Conflict { reason })
}

/// Every signed-in user may see what is running.
async fn build(State(operator): State<Operator>, _: User) -> Reply<Build> {
    Ok(Json(current(&operator).build))
}

async fn state(State(operator): State<Operator>, user: User) -> Reply<MaintenanceState> {
    user.authorize(Action::ViewConfiguration, None)?;
    Ok(Json(current(&operator)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct UpdateCheck {
    channel: UpdateChannel,
}

async fn check(
    State(operator): State<Operator>,
    user: User,
    input: Body<UpdateCheck>,
) -> Reply<Option<UpdateOffer>> {
    user.authorize(Action::ManageConfiguration, None)?;
    let offer = hook(&operator)?.check(body(input)?.channel).await;
    offer.map(Json).map_err(|reason| invalid("update", &reason))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct InstallUpdate {
    /// Of the offer to install.
    version: String,
}

async fn install(State(operator): State<Operator>, user: User, input: Body<InstallUpdate>) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let version = body(input)?.version;
    hook(&operator)?.install(&version).map_err(refused)?;
    tracing::info!(user = user.user_id(), %version, "update started from the console");
    Ok(NoContent)
}

async fn rollback(State(operator): State<Operator>, user: User) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    hook(&operator)?.rollback().await.map_err(refused)?;
    tracing::info!(
        user = user.user_id(),
        "executable rolled back from the console"
    );
    Ok(NoContent)
}

async fn restart(State(operator): State<Operator>, user: User) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    hook(&operator)?.restart().map_err(refused)?;
    tracing::info!(user = user.user_id(), "restart requested from the console");
    Ok(NoContent)
}

async fn rotate_master_key(State(operator): State<Operator>, user: User) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    hook(&operator)?.rotate_master_key().map_err(refused)?;
    tracing::info!(user = user.user_id(), "master key rotation requested");
    Ok(NoContent)
}

async fn announcements(State(operator): State<Operator>, user: User) -> Reply<Vec<Announcement>> {
    user.authorize(Action::ViewConfiguration, None)?;
    Ok(Json(match &operator.maintenance {
        Some(hook) => hook.announcements().await,
        None => Vec::new(),
    }))
}
