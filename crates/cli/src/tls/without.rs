//! In place of `tls` when the feature is off.
use crate::{Result, config::Config};
use gproxy::{cache::Cache, standard::Credentials};
use gproxy_axum::{Server, operator::Operator};
use std::{convert::Infallible, io, net::SocketAddr, sync::Arc};

pub struct Host;
pub struct Tls;

impl Host {
    pub fn new(_: Credentials, _: Arc<dyn Cache>) -> Self {
        Self
    }

    pub async fn url(&self, _: &Config) -> Result<Option<String>> {
        Ok(None)
    }

    pub async fn open(self, _: &Config, _: Option<&str>, _: SocketAddr) -> Result<Tls> {
        Ok(Tls)
    }
}

impl Tls {
    pub async fn run(self) -> Infallible {
        std::future::pending().await
    }
}

pub fn manage(operator: Operator, _: &Tls, _: SocketAddr) -> Operator {
    operator
}

pub fn serve<S: Future<Output = ()> + Send + 'static>(
    server: Server,
    _: &Tls,
    shutdown: S,
) -> impl Future<Output = io::Result<()>> + use<S> {
    server.serve(shutdown)
}
