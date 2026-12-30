use crate::{ConnectionConfig, Error};
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
use {
    crate::{ProxyConfig, RetryPolicy},
    std::time::Duration,
};

/// Cloning a wreq handle shares its internal socket pool.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub enum Client {
    #[cfg(feature = "wreq")]
    Wreq(wreq::Client),
    /// A transport the host built itself, handed to the pool through
    /// `ClientPool::with_client`. No profile setting applies to it: the host
    /// already decided what this client does.
    Host(std::sync::Arc<dyn crate::OutboundClient>),
}

/// wasm32 transports. `Backend` in the profile is a native choice; here every
/// profile resolves to the JS host's fetch unless the host injected its own
/// transport.
#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub enum Client {
    #[cfg(feature = "fetch")]
    Fetch(crate::FetchClient),
    Host(std::sync::Arc<dyn crate::OutboundClient>),
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

#[cfg(target_arch = "wasm32")]
impl Client {
    #[cfg(feature = "fetch")]
    pub(crate) fn build(config: &ConnectionConfig, http1_only: bool) -> Result<Self, Error> {
        let _ = http1_only;
        crate::FetchClient::with_config(config).map(Self::Fetch)
    }
    #[cfg(not(feature = "fetch"))]
    pub(crate) fn build(config: &ConnectionConfig, http1_only: bool) -> Result<Self, Error> {
        let _ = http1_only;
        Err(Error::BackendUnavailable(config.backend))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Client {
    pub(crate) fn build(config: &ConnectionConfig, http1_only: bool) -> Result<Self, Error> {
        #[cfg(feature = "wreq")]
        {
            let build = |http1_only| {
                wreq_builder(config, http1_only)?
                    .build()
                    .map(Self::Wreq)
                    .map_err(Error::Wreq)
            };
            let Some(crate::EmulationConfig::Cli { profile }) = &config.emulation else {
                return build(http1_only);
            };
            Ok(match profile {
                crate::cli::CliProfile::Claude if !http1_only => {
                    Self::Host(std::sync::Arc::new(crate::cli::ClaudeClient {
                        sdk: build(false)?,
                        other: build(true)?,
                    }))
                }
                crate::cli::CliProfile::Copilot if !http1_only => Self::Host(std::sync::Arc::new(
                    crate::cli::CopilotClient::new(build(false)?),
                )),
                _ => build(http1_only)?,
            })
        }
        #[cfg(not(feature = "wreq"))]
        {
            let _ = http1_only;
            Err(Error::BackendUnavailable(config.backend))
        }
    }

    #[cfg(feature = "wreq")]
    /// For a caller that vetted a name's addresses before fetching it: without
    /// the pin the client resolves the name a second time, and a name that
    /// answers differently the second time (DNS rebinding) reaches an address
    /// nobody vetted. Not pooled: each vetted destination is its own client.
    pub fn pinned(
        config: &ConnectionConfig,
        host: &str,
        addrs: &[std::net::IpAddr],
    ) -> Result<Self, Error> {
        let addrs = addrs.iter().map(|ip| std::net::SocketAddr::new(*ip, 0));
        wreq_builder(config, false)?
            .resolve_to_addrs(host.to_owned(), addrs)
            .build()
            .map(Self::Wreq)
            .map_err(Error::Wreq)
    }
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
fn wreq_builder(config: &ConnectionConfig, http1_only: bool) -> Result<wreq::ClientBuilder, Error> {
    let mut builder = wreq::Client::builder();
    if let Some(emulation) = &config.emulation {
        builder = emulation.apply(builder, http1_only)?;
    }
    builder = builder
        .connect_timeout(Duration::from_millis(config.connect_timeout_ms.into()))
        .pool_idle_timeout(Duration::from_millis(config.pool_idle_timeout_ms.into()))
        .pool_max_idle_per_host(config.pool_max_idle_per_host as usize)
        .redirect(if config.redirect_max_hops == 0 {
            wreq::redirect::Policy::none()
        } else {
            wreq::redirect::Policy::limited(config.redirect_max_hops as usize)
        })
        .retry(match config.retry {
            RetryPolicy::Never => wreq::retry::Policy::never(),
            RetryPolicy::Default => wreq::retry::Policy::default(),
        })
        .gzip(config.gzip)
        .brotli(config.brotli)
        .deflate(config.deflate)
        .zstd(config.zstd);
    if http1_only {
        builder = builder.http1_only();
    }
    builder = match &config.proxy {
        ProxyConfig::Direct => builder.no_proxy(),
        ProxyConfig::System => builder,
        ProxyConfig::Explicit { url } => builder
            .no_proxy()
            .proxy(wreq::Proxy::all(url.as_str()).map_err(Error::Wreq)?),
    };
    Ok(builder)
}
