//! The CLI serves management and proxy requests on one HTTP listener.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod announcements;
pub mod args;
mod bootstrap;
pub mod config;
pub mod host;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod maintenance;
pub mod migrate;
mod secrets;
pub mod service;
mod storage;
pub mod tls;
pub mod transfer;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod update;

use gproxy_axum::{Api, Certificate, CustomConsole, Listener, Management, Server};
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
    serve_console: bool,
    certificate: Option<Certificate>,
) -> Server {
    let mut server = Server::new(listener, api, management);
    if let Some(certificate) = certificate {
        server = server.with_tls(certificate);
    }
    match serve_console {
        true => server.with_console(asset, console),
        false => server,
    }
}

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn context<E: Display>(what: &'static str) -> impl FnOnce(E) -> Box<dyn Error + Send + Sync> {
    move |error| format!("{what}: {error}").into()
}
