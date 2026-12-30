//! In place of `tls` when the feature is off.
use crate::{Result, config::Config};
use gproxy_axum::Server;
use std::{io, net::SocketAddr};

pub enum Tls {}

impl Tls {
    pub async fn run(self) -> Result<()> {
        match self {}
    }
}

pub async fn open(_: &Config, _: Option<&str>, _: SocketAddr) -> Result<Option<Tls>> {
    Ok(None)
}

pub fn serve<S: Future<Output = ()> + Send + 'static>(
    server: Server,
    _: Option<&Tls>,
    shutdown: S,
) -> impl Future<Output = io::Result<()>> + use<S> {
    server.serve(shutdown)
}
