//! The console that replaces the built-in one.
use super::{Action, Body, Done, Failure, Reply, User, body, invalid};
use crate::{CustomConsole, console::ConsoleBundle, contract::routes, operator::Operator};
use axum::{Json, Router, extract::State, response::NoContent};
use base64::{Engine, engine::general_purpose::STANDARD};
use gyrcora::management::ManagementError;
use serde::Deserialize;

pub(super) const MAX_UPLOAD: usize = 128 << 20;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/console" => bundle;
    put "/admin/api/operator/console" => install;
    delete "/admin/api/operator/console" => remove;
}

fn console(operator: &Operator) -> Result<&CustomConsole, Failure> {
    let console = operator.console.as_deref();
    console.ok_or(Failure(ManagementError::Unavailable))
}

async fn bundle(State(operator): State<Operator>, user: User) -> Reply<Option<ConsoleBundle>> {
    user.authorize(Action::ViewConfiguration, None)?;
    Ok(Json(console(&operator)?.bundle().await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct InstallConsole {
    /// A ZIP archive in Base64.
    archive: String,
}

async fn install(
    State(operator): State<Operator>,
    user: User,
    input: Body<InstallConsole>,
) -> Reply<ConsoleBundle> {
    user.authorize(Action::ManageConfiguration, None)?;
    let archive = STANDARD
        .decode(body(input)?.archive)
        .map_err(|_| invalid("archive", "expected Base64"))?;
    let installed = console(&operator)?.install(archive).await;
    installed
        .map(Json)
        .map_err(|reason| invalid("archive", &reason))
}

async fn remove(State(operator): State<Operator>, user: User) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    console(&operator)?.remove().await.map_err(|error| {
        tracing::error!(%error, "the uploaded console cannot be removed");
        ManagementError::Unavailable
    })?;
    Ok(NoContent)
}
