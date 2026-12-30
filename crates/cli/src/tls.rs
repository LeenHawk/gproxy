//! HTTPS of `gproxy-tls` with the settings of this host.
use crate::{
    Result,
    args::{self, flag, list, text},
    config::Config,
};
use futures_util::future::BoxFuture;
use gproxy_axum::Server;
use gproxy_tls::Challenge;
pub use gproxy_tls::{Settings, Tls};
use std::{io, net::SocketAddr, str::FromStr};

fn number<T: FromStr>(value: Option<String>, name: &str, default: T) -> Result<T> {
    text(value).map_or(Ok(default), |value| {
        let parsed = value.parse();
        parsed.map_err(|_| format!("{name} is not a valid number").into())
    })
}

pub fn merge(file: Option<Settings>, options: args::Tls) -> Result<Option<Settings>> {
    let given = file.is_some();
    let file = file.unwrap_or_default();
    let tls = Settings {
        names: list(options.tls_names).unwrap_or(file.names),
        cert: text(options.tls_cert).map(Into::into).or(file.cert),
        key: text(options.tls_key).map(Into::into).or(file.key),
        challenge: match text(options.tls_challenge).as_deref() {
            None => file.challenge,
            Some("http") => Challenge::Http,
            Some("tls") => Challenge::Tls,
            Some(_) => return Err("tls-challenge must be http or tls".into()),
        },
        http_port: number(options.tls_http_port, "tls-http-port", file.http_port)?,
        cloudflare_token: text(options.tls_cloudflare_token).or(file.cloudflare_token),
        dns_command: text(options.tls_dns_command)
            .map(Into::into)
            .or(file.dns_command),
        dns_wait_secs: number(options.tls_dns_wait, "tls-dns-wait", file.dns_wait_secs)?,
        staging: flag(options.tls_staging, "tls-staging")?.unwrap_or(file.staging),
        directory: file.directory,
    };
    // A challenge alone means that the names were forgotten.
    let wanted = given || !tls.names.is_empty() || tls.cert.is_some() || tls.key.is_some();
    if !wanted && !tls.uses_dns() {
        return Ok(None);
    }
    tls.check().map(Some)
}

/// `base` is the public address, if there is one.
pub async fn open(config: &Config, base: Option<&str>, address: SocketAddr) -> Result<Option<Tls>> {
    let Some(settings) = config.tls.clone() else {
        return Ok(None);
    };
    // Behind a port mapping only the public address has the right port.
    let port = base
        .and_then(|base| url::Url::parse(base).ok())
        .filter(|url| url.scheme() == "https")
        .and_then(|url| url.port_or_known_default())
        .unwrap_or(address.port());
    Tls::open(settings, &config.data_dir, config.host, port)
        .await
        .map(Some)
}

pub fn serve(
    server: Server,
    tls: Option<&Tls>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> BoxFuture<'static, io::Result<()>> {
    match tls {
        Some(tls) => Box::pin(server.serve_on(tls.wrap(), shutdown)),
        None => Box::pin(server.serve(shutdown)),
    }
}
