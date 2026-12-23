//! The app serves the same HTTP surfaces as the CLI and shares management with Tauri.
#![forbid(unsafe_code)]

mod ipc;

use axum::http::HeaderValue;
use gpmux_axum::{Api, Listener, Management, Server};

pub struct Desktop {
    pub server: Server,
    pub management: Management,
}

impl Desktop {
    pub fn new(listener: Listener, api: Api, management: Management) -> Self {
        Self {
            server: Server::new(listener, api, management.clone()),
            management,
        }
    }

    /// Register the in-process console on the Tauri builder. Only IPC carries this credential.
    pub fn install<R: tauri::Runtime>(
        &self,
        builder: tauri::Builder<R>,
        mut authorization: HeaderValue,
    ) -> tauri::Builder<R> {
        authorization.set_sensitive(true);
        ipc::install(
            builder,
            ipc::Console {
                routes: self.management.clone(),
                authorization,
            },
        )
    }
}
