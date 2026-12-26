//! Outbound proxies and connection profiles.
//!
//! Proxy URLs may contain passwords and fingerprints may contain headers, so no
//! message quotes either of them.
use super::{
    document::Data,
    report::Report,
    source::{ConnectionProfile, Provider},
};
use crate::Result;
use gpmux::{
    client::{Backend, ClientPool, ConnectionConfig, EmulationConfig, ProxyConfig, RetryPolicy},
    config::{ClientProfile, Document, NetworkBinding, NetworkSettings, carries_secret},
    management::ManagementError,
    standard::Credentials,
};
use std::{collections::BTreeMap, num::NonZeroU32};
use url::{Position, Url};

/// The inner error is why v5 cannot use a setting.
type Converted<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub struct Network {
    settings: NetworkSettings,
    providers: BTreeMap<String, NetworkBinding>,
    credentials: BTreeMap<String, NetworkBinding>,
    /// Providers that would not connect the way they did in v4, and why.
    pub refused: BTreeMap<String, String>,
    /// v5 names by v4 profile ID.
    profiles: BTreeMap<String, String>,
    /// v5 names by URL.
    proxies: BTreeMap<String, String>,
}

impl Network {
    pub async fn convert(data: &Data, vault: &Credentials, report: &mut Report) -> Result<Self> {
        let mut network = Self::default();
        let clients = ClientPool::default();
        for row in &data.connection_profiles {
            let profile = match client_profile(row, &clients, report).await {
                Ok(profile) => profile,
                Err(reason) => {
                    report.skipped("connection_profiles", "v5 cannot use it");
                    report.warn(format!(
                        "connection profile {}: left out, {reason}",
                        row.name
                    ));
                    continue;
                }
            };
            let profiles = &mut network.settings.profiles;
            let mut name = row.name.trim().to_owned();
            if matches!(name.as_str(), "" | "channel") || profiles.contains_key(&name) {
                name = format!("v4-{}", row.id);
            }
            profiles.insert(name.clone(), profile);
            network.profiles.insert(row.id.clone(), name);
            report.migrated("connection_profiles");
        }

        let settings = &data.settings;
        network.settings.defaults = network
            .binding(vault, &settings.proxy, &settings.connection_profile_id)
            .await?
            .map_err(|reason| {
                format!(
                    "the global network settings of v4 cannot be carried over: {reason}. Change \
                     them in v4, then copy or export it again"
                )
            })?;
        for row in &data.providers {
            match network
                .binding(vault, &row.proxy, &row.connection_profile_id)
                .await?
            {
                Ok(binding) => {
                    network.providers.insert(row.id.clone(), binding);
                }
                Err(reason) => {
                    network.refused.insert(row.id.clone(), reason.to_owned());
                }
            }
        }
        for row in &data.credentials {
            match network
                .binding(vault, &row.proxy, &row.connection_profile_id)
                .await?
            {
                Ok(binding) => {
                    network.credentials.insert(row.id.clone(), binding);
                }
                Err(reason) => {
                    let reason = format!("credential {}: {reason}", row.id);
                    let refused = network.refused.entry(row.provider_id.clone());
                    refused.or_insert(reason);
                }
            }
        }
        Ok(network)
    }

    pub fn apply(mut self, document: &mut Document) {
        let set = |binding: Option<NetworkBinding>| binding.filter(|b| *b != Default::default());
        document.network = self.settings;
        for provider in &mut document.providers {
            provider.network = set(self.providers.remove(&provider.id));
            for credential in &mut provider.credentials {
                credential.network = set(self.credentials.remove(&credential.id));
            }
        }
    }

    /// The binding of an MCP server, which is not among the providers.
    pub async fn server(
        &mut self,
        vault: &Credentials,
        row: &Provider,
    ) -> Result<Converted<Option<NetworkBinding>>> {
        let binding = self
            .binding(vault, &row.proxy, &row.connection_profile_id)
            .await?;
        Ok(binding.map(|binding| Some(binding).filter(|b| *b != Default::default())))
    }

    async fn binding(
        &mut self,
        vault: &Credentials,
        proxy: &Option<String>,
        profile: &Option<String>,
    ) -> Result<Converted<NetworkBinding>> {
        let profile = match profile {
            None => None,
            Some(id) => match self.profiles.get(id) {
                Some(name) => Some(name.clone()),
                None => return Ok(Err("its connection profile was left out")),
            },
        };
        let proxy = match serde_json::from_str(proxy.as_deref().unwrap_or("null")) {
            Ok(None) => None,
            Ok(Some(ProxyConfig::Direct)) => Some("direct".to_owned()),
            Ok(Some(ProxyConfig::System)) => Some("system".to_owned()),
            Ok(Some(ProxyConfig::Explicit { url })) => match self.proxy(vault, &url).await? {
                Some(name) => Some(name),
                None => return Ok(Err("its proxy is not an HTTP(S) or SOCKS URL")),
            },
            Err(_) => return Ok(Err("its proxy setting is malformed")),
        };
        Ok(Ok(NetworkBinding { proxy, profile }))
    }

    /// The name of the encrypted proxy. None if v5 does not support the URL.
    async fn proxy(&mut self, vault: &Credentials, url: &str) -> Result<Option<String>> {
        let Ok(parsed) = Url::parse(url.trim()) else {
            return Ok(None);
        };
        // v4 ignored whatever follows the authority.
        let url = &parsed[..Position::BeforePath];
        if let Some(name) = self.proxies.get(url) {
            return Ok(Some(name.clone()));
        }
        let reference = match vault.save_proxy(url).await {
            Ok(reference) => reference,
            Err(ManagementError::InvalidField { .. }) => return Ok(None),
            Err(error) => return Err(format!("cannot store a proxy: {error}").into()),
        };
        let name = format!("v4-proxy-{}", self.proxies.len() + 1);
        self.settings.proxies.insert(name.clone(), reference);
        self.proxies.insert(url.to_owned(), name.clone());
        Ok(Some(name))
    }
}

/// A v4 profile replaced the channel's client settings as a whole, so every
/// field is set.
async fn client_profile(
    row: &ConnectionProfile,
    clients: &ClientPool,
    report: &mut Report,
) -> Converted<ClientProfile> {
    let backend: Backend = serde_json::from_value(row.backend.as_str().into())
        .map_err(|_| "its backend is unknown")?;
    let retry: RetryPolicy = serde_json::from_value(row.retry.as_str().into())
        .map_err(|_| "its retry policy is unknown")?;
    let connect_timeout_ms =
        NonZeroU32::new(row.connect_timeout_ms).ok_or("its connect timeout is zero")?;
    let malformed = "its fingerprint is malformed";
    let mut emulation: Option<EmulationConfig> =
        serde_json::from_str(row.emulation.as_deref().unwrap_or("null")).map_err(|_| malformed)?;
    if let Some(EmulationConfig::Custom(fingerprint)) = &mut emulation
        && let Some(headers) = &mut fingerprint.headers
    {
        let all = headers.len();
        headers.retain(|(name, _)| !carries_secret(name));
        if headers.len() != all {
            report.warn(format!(
                "connection profile {}: default headers that can hold a secret are not carried \
                 over. Set them in the encrypted settings of the providers that need them",
                row.name
            ));
        }
    }
    if row.redirect_max_hops > 0 {
        report.warn(format!(
            "connection profile {}: v5 does not follow redirects, v4 followed up to {}",
            row.name, row.redirect_max_hops
        ));
    }
    let config = ConnectionConfig {
        backend,
        emulation,
        gzip: row.gzip,
        brotli: row.brotli,
        deflate: row.deflate,
        zstd: row.zstd,
        retry,
        connect_timeout_ms: row.connect_timeout_ms,
        pool_idle_timeout_ms: row.pool_idle_timeout_ms,
        pool_max_idle_per_host: row.pool_max_idle_per_host,
        ..Default::default()
    };
    clients
        .get(&config)
        .await
        .map_err(|_| "v5 cannot build a client from it")?;
    Ok(ClientProfile {
        proxy: None,
        backend: Some(backend),
        retry: Some(retry),
        connect_timeout_ms: Some(connect_timeout_ms),
        pool_idle_timeout_ms: Some(row.pool_idle_timeout_ms),
        pool_max_idle_per_host: Some(row.pool_max_idle_per_host),
        gzip: Some(row.gzip),
        brotli: Some(row.brotli),
        deflate: Some(row.deflate),
        zstd: Some(row.zstd),
        // The text "null" turns the channel's own fingerprint off.
        emulation: Some(serde_json::to_string(&config.emulation).map_err(|_| malformed)?),
    })
}
