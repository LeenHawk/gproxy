//! The CLI serves management and proxy requests on one HTTP listener.
#![forbid(unsafe_code)]

use gpmux_axum::{Api, Listener, Management, Server};

pub fn server(listener: Listener, api: Api, management: Management) -> Server {
    Server::new(listener, api).with_management(management)
}
