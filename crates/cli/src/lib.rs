//! The CLI serves management and proxy requests on one HTTP listener.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod announcements;
mod bootstrap;
pub mod config;
pub mod host;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod maintenance;
pub mod migrate;
mod secrets;
mod storage;
pub mod transfer;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod update;

use gpmux_axum::{Api, Listener, Management, Server};
use std::{error::Error, fmt::Display};

#[cfg(feature = "console")]
include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub fn server(listener: Listener, api: Api, management: Management) -> Server {
    let server = Server::new(listener, api, management);
    #[cfg(feature = "console")]
    let server = server.with_console(asset);
    server
}

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn context<E: Display>(what: &'static str) -> impl FnOnce(E) -> Box<dyn Error + Send + Sync> {
    move |error| format!("{what}: {error}").into()
}
