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

use gyrcora_axum::{Api, CustomConsole, Listener, Management, Server};
use std::{error::Error, fmt::Display, sync::Arc};

#[cfg(feature = "console")]
include!(concat!(env!("OUT_DIR"), "/assets.rs"));

#[cfg(not(feature = "console"))]
fn asset(_: &str) -> Option<(&'static str, &'static [u8])> {
    None
}

pub fn server(
    listener: Listener,
    api: Api,
    management: Management,
    console: Arc<CustomConsole>,
) -> Server {
    Server::new(listener, api, management).with_console(asset, console)
}

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn context<E: Display>(what: &'static str) -> impl FnOnce(E) -> Box<dyn Error + Send + Sync> {
    move |error| format!("{what}: {error}").into()
}
