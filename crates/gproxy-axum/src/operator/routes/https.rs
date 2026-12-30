//! HTTPS of the listener and its certificate.
use super::{super::https as host, Action, Body, Done, Failure, Reply, User, body, invalid};
use crate::{contract::routes, operator::Operator};
use axum::{Json, Router, extract::State, response::NoContent};
use gproxy::management::ManagementError;
use host::{Https, HttpsChange, HttpsState};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/https" => state;
    put "/admin/api/operator/https" => change;
    post "/admin/api/operator/https/retry" => retry;
}

fn hook(operator: &Operator) -> Result<&dyn Https, Failure> {
    let hook = operator.https.as_deref();
    hook.ok_or(Failure(ManagementError::Unavailable))
}

/// None if this host has no HTTPS.
async fn state(State(operator): State<Operator>, user: User) -> Reply<Option<HttpsState>> {
    user.authorize(Action::ViewConfiguration, None)?;
    let Some(hook) = &operator.https else {
        return Ok(Json(None));
    };
    let state = hook.state().await.map_err(|error| {
        tracing::error!(%error, "the HTTPS settings cannot be read");
        ManagementError::Unavailable
    })?;
    Ok(Json(Some(state)))
}

async fn change(State(operator): State<Operator>, user: User, input: Body<HttpsChange>) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let changed = hook(&operator)?.change(body(input)?).await;
    changed.map_err(|reason| invalid("https", &reason))?;
    tracing::info!(user = user.user_id(), "HTTPS changed from the console");
    Ok(NoContent)
}

async fn retry(State(operator): State<Operator>, user: User) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    hook(&operator)?.retry();
    Ok(NoContent)
}
