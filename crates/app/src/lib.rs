//! Only proxy traffic reaches the desktop HTTP listener.
#![forbid(unsafe_code)]

use gpmux_axum::{Api, Listener, Management, Server};

pub struct Desktop {
    pub server: Server,
    pub management: Management,
}

impl Desktop {
    pub fn new(listener: Listener, api: Api, management: Management) -> Self {
        Self {
            server: Server::new(listener, api),
            management,
        }
    }
}
