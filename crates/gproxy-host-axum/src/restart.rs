//! Restarting the process from the console: a trait the host implements, and
//! two routes that exist only when one did.
//!
//! A restart ends every in-flight request and every upstream connection and
//! starts the process again on the executable already on disk. It is the
//! operator's way out of state that lives only in the process, such as
//! keep-alive connections opened on a network route that has since changed.
//!
//! How a process restarts is the host's business: the server replaces its own
//! image or exits for its supervisor, the desktop shell relaunches the
//! application. This crate declares the shape, as [`update`](crate::update)
//! does, and names no platform type.
//!
//! | Route | What it does |
//! |---|---|
//! | `GET /admin/api/restart` | how this host would restart; no side effect |
//! | `POST /admin/api/restart` | restart now |
//!
//! Instance scope only, by the same undeclared-section rule as the update
//! routes.

use std::sync::Arc;

use axum::{
    Extension, Router,
    extract::State,
    response::{IntoResponse, Response},
    routing::get,
};
use gproxy_app::{AdminScope, require_section};
use gproxy_seaorm::BatchConnectionTrait;
use serde::{Deserialize, Serialize};

use crate::{HostState, error::ErrorResponse, update::UpdateFailure};

const SECTION: &str = "restart";

/// What a host that can restart itself does about it.
///
/// Injected through [`HostState::with_restart`]. A host that supplies none has
/// no restart routes.
pub trait RestartService: Send + Sync {
    /// How the process restarts: `re-exec`, `supervisor`, `relaunch`, or
    /// `none` when it was configured not to.
    fn mode(&self) -> String;

    /// Schedule the restart and return, so the answer is written before the
    /// process goes away.
    fn restart(&self) -> Result<(), UpdateFailure>;
}

/// How this host restarts, or is about to.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "documentation", derive(schemars::JsonSchema))]
pub struct RestartMode {
    pub restart: String,
}

pub(crate) fn routes<C>() -> Router<HostState<C>>
where
    C: BatchConnectionTrait + Send + Sync + 'static,
{
    Router::new().route("/restart", get(mode::<C>).post(restart::<C>))
}

async fn mode<C>(
    State(state): State<HostState<C>>,
    Extension(scope): Extension<AdminScope>,
) -> Response
where
    C: BatchConnectionTrait + Send + Sync + 'static,
{
    match instance_service(&state, &scope) {
        Ok(service) => crate::error::ok_json(&RestartMode {
            restart: service.mode(),
        }),
        Err(response) => *response,
    }
}

async fn restart<C>(
    State(state): State<HostState<C>>,
    Extension(scope): Extension<AdminScope>,
) -> Response
where
    C: BatchConnectionTrait + Send + Sync + 'static,
{
    let service = match instance_service(&state, &scope) {
        Ok(service) => service,
        Err(response) => return *response,
    };
    match service.restart() {
        Ok(()) => crate::error::ok_json(&RestartMode {
            restart: service.mode(),
        }),
        Err(failure) => failure.into_response(),
    }
}

fn instance_service<'a, C>(
    state: &'a HostState<C>,
    scope: &AdminScope,
) -> Result<&'a Arc<dyn RestartService>, Box<Response>> {
    if let Err(error) = require_section(scope, SECTION) {
        return Err(Box::new(ErrorResponse(error).into_response()));
    }
    state.restart().ok_or_else(|| {
        Box::new(UpdateFailure::configuration("this host cannot restart itself").into_response())
    })
}

#[cfg(feature = "documentation")]
pub(crate) fn document(api: &mut crate::documentation::Api) {
    api.get::<RestartMode>("/admin/api/restart", SECTION);
    api.action::<RestartMode>("/admin/api/restart", SECTION);
    let methods = api.document["paths"]["/admin/api/restart"]
        .as_object_mut()
        .unwrap();
    for operation in methods.values_mut() {
        operation["x-runtime-condition"] =
            serde_json::json!("Host with a restart service configured");
    }
}
