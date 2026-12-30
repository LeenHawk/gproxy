use crate::ipc::Access;
use axum::http::HeaderValue;
use cli::{
    Result,
    args::Options,
    config::Config,
    host::{self, Instance},
    maintenance::Executable,
};
use std::{net::SocketAddr, path::Path};
use tokio::net::TcpListener;

pub async fn start(dir: &Path) -> Result<(Instance, Access)> {
    let mut config = Config::desktop(Options::from_env()?, dir)?;
    if config.public_base_url.is_none() {
        config.port = free_address(config.listen()).await.port();
    }
    let executable = Executable::desktop(&config)?;
    let instance = host::start(config, Some(executable.hook())).await?;
    let mut authorization = HeaderValue::from_str(instance.authorization())?;
    authorization.set_sensitive(true);
    let access = Access {
        routes: instance.management(),
        authorization,
    };
    Ok((instance, access))
}

/// Another gateway may hold the port. The next nine are tried, and the
/// application shows the result. If all are taken, startup reports the first.
async fn free_address(listen: SocketAddr) -> SocketAddr {
    let first = listen.port();
    for port in first..=first.saturating_add(9) {
        let address = SocketAddr::new(listen.ip(), port);
        if TcpListener::bind(address).await.is_ok() {
            return address;
        }
    }
    listen
}
