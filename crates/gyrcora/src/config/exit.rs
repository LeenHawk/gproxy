//! The addresses that upstreams see through a proxy.
use super::{ClientProxy, Result, Snapshot, network, proxy_address, proxy_url};
use crate::{
    client::{ConnectionConfig, OutboundClient, ProxyConfig},
    standard::Credentials,
    transport::{Body, Request},
};
use futures_util::{StreamExt, future::join};
use http::{HeaderMap, Method};
use serde::{Deserialize, Serialize};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

const IPV4: &str = "https://ipv4.icanhazip.com";
const IPV6: &str = "https://ipv6.icanhazip.com";
const PATH: &str = "/cdn-cgi/trace";
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 8 << 10;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProbeProxy {
    /// Not saved yet.
    Url(String),
    Proxy(ClientProxy),
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProxyExits {
    pub ipv4: ProxyExit,
    pub ipv6: ProxyExit,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProxyExit {
    Reached {
        ip: IpAddr,
        /// Two letters.
        country: Option<String>,
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        latency_ms: u64,
    },
    Failed(ExitFailure),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ExitFailure {
    Connection,
    Timeout,
    Response,
}

impl Snapshot {
    pub async fn proxy_exits(&self, vault: &Credentials, probe: ProbeProxy) -> Result<ProxyExits> {
        let proxy = match probe {
            ProbeProxy::Proxy(proxy) => proxy.open(vault).await?,
            ProbeProxy::Url(url) => {
                let url = proxy_url(&url);
                proxy_address(&url)?;
                ProxyConfig::Explicit { url: url.into() }
            }
        };
        let config = ConnectionConfig {
            proxy,
            ..Default::default()
        };
        let client = self.network.clients.get(&config).await;
        let client =
            client.map_err(|_| network::invalid("url", "could not construct HTTP client"))?;
        let (ipv4, ipv6) = join(probe_exit(&*client, IPV4), probe_exit(&*client, IPV6)).await;
        Ok(ProxyExits { ipv4, ipv6 })
    }
}

async fn probe_exit(client: &dyn OutboundClient, endpoint: &str) -> ProxyExit {
    let exit = tokio::time::timeout(TIMEOUT, trace(client, endpoint)).await;
    exit.unwrap_or(Err(ExitFailure::Timeout))
        .unwrap_or_else(ProxyExit::Failed)
}

async fn trace(
    client: &dyn OutboundClient,
    endpoint: &str,
) -> std::result::Result<ProxyExit, ExitFailure> {
    let started = Instant::now();
    let request = Request {
        method: Method::GET,
        path: PATH.into(),
        query: None,
        headers: HeaderMap::new(),
        body: Body::Complete(Default::default()),
    };
    let response = client.send(endpoint, request).await;
    let response = response.map_err(|_| ExitFailure::Connection)?;
    if !response.status.is_success() {
        return Err(ExitFailure::Response);
    }
    let mut bytes = Vec::new();
    match response.body {
        Body::Complete(body) => bytes.extend_from_slice(&body),
        Body::Stream(mut stream) => {
            while let Some(part) = stream.next().await {
                bytes.extend_from_slice(&part.map_err(|_| ExitFailure::Connection)?);
                if bytes.len() > MAX_BYTES {
                    return Err(ExitFailure::Response);
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let value = |name: &str| {
        let mut fields = text.lines().filter_map(|line| line.split_once('='));
        fields.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let ip = value("ip").and_then(|ip| ip.parse().ok());
    Ok(ProxyExit::Reached {
        ip: ip.ok_or(ExitFailure::Response)?,
        country: value("loc").map(str::to_owned),
        latency_ms: started.elapsed().as_millis() as u64,
    })
}
