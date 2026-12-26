//! Immutable network policy for one configuration revision. Only opaque proxy
//! references and public addresses may enter a document or its history.
use super::{Document, Provider, Result, Snapshot};
use crate::{
    client::{Backend, ClientPool, ConnectionConfig, EmulationConfig, ProxyConfig, RetryPolicy},
    management::ManagementError,
    standard::Credentials,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct NetworkSettings {
    pub max_clients: NonZeroU32,
    pub client_idle_secs: NonZeroU32,
    pub defaults: NetworkBinding,
    /// Read only when importing split network settings.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub proxies: BTreeMap<String, ProxyRef>,
    pub profiles: BTreeMap<String, ClientProfile>,
}

impl NetworkSettings {
    /// The revisions of all proxies in use.
    pub(crate) fn proxies(&self) -> Vec<i64> {
        self.profiles
            .values()
            .filter_map(|profile| match &profile.proxy {
                Some(ClientProxy::Explicit(proxy)) => Some(proxy.revision),
                _ => None,
            })
            .collect()
    }
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            max_clients: NonZeroU32::new(256).unwrap(),
            client_idle_secs: NonZeroU32::new(600).unwrap(),
            defaults: Default::default(),
            proxies: Default::default(),
            profiles: Default::default(),
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct NetworkBinding {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub proxy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct ProviderTimeouts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline_secs: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_idle_secs: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<NonZeroU32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProxyRef {
    pub revision: i64,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ClientProxy {
    Direct,
    System,
    Explicit(ProxyRef),
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct ClientProfile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ClientProxy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<Backend>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connect_timeout_ms: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_idle_timeout_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_max_idle_per_host: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gzip: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brotli: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deflate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zstd: Option<bool>,
    /// JSON null disables the channel identity. An absent field inherits it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulation: Option<String>,
}

fn invalid(field: impl Into<String>, reason: &str) -> ManagementError {
    ManagementError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

impl ClientProfile {
    fn apply(&self, config: &mut ConnectionConfig) -> Result<()> {
        config.backend = self.backend.unwrap_or(config.backend);
        config.retry = self.retry.unwrap_or(config.retry);
        config.connect_timeout_ms = self
            .connect_timeout_ms
            .map(NonZeroU32::get)
            .unwrap_or(config.connect_timeout_ms);
        config.pool_idle_timeout_ms = self
            .pool_idle_timeout_ms
            .unwrap_or(config.pool_idle_timeout_ms);
        config.pool_max_idle_per_host = self
            .pool_max_idle_per_host
            .unwrap_or(config.pool_max_idle_per_host);
        config.gzip = self.gzip.unwrap_or(config.gzip);
        config.brotli = self.brotli.unwrap_or(config.brotli);
        config.deflate = self.deflate.unwrap_or(config.deflate);
        config.zstd = self.zstd.unwrap_or(config.zstd);
        if let Some(json) = &self.emulation {
            config.emulation = serde_json::from_str(json)
                .map_err(|_| invalid("network.profiles", "invalid TLS or HTTP fingerprint"))?;
            if let Some(EmulationConfig::Custom(fingerprint)) = &config.emulation
                && fingerprint
                    .headers
                    .iter()
                    .flatten()
                    .any(|(name, _)| carries_secret(name))
            {
                return Err(invalid(
                    "network.profiles",
                    "headers with a secret belong in the encrypted provider settings",
                ));
            }
        }
        Ok(())
    }
}

/// Client profiles are not encrypted.
pub fn carries_secret(header: &str) -> bool {
    let name = header.to_ascii_lowercase();
    [
        "auth",
        "cookie",
        "credential",
        "key",
        "password",
        "secret",
        "signature",
        "token",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// `socks://` is a common spelling of SOCKS5 that no client accepts.
pub(crate) fn proxy_url(url: &str) -> std::borrow::Cow<'_, str> {
    match url.strip_prefix("socks://") {
        Some(rest) => format!("socks5://{rest}").into(),
        None => url.into(),
    }
}

pub(crate) fn proxy_address(url: &str) -> Result<String> {
    let error = || {
        invalid(
            "url",
            "expected an HTTP(S) or SOCKS proxy URL without a path, query or fragment",
        )
    };
    let parsed = url::Url::parse(url).map_err(|_| error())?;
    if !matches!(
        parsed.scheme(),
        "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
    ) || !parsed.has_host()
        || !matches!(parsed.path(), "" | "/")
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(error());
    }
    Ok(format!(
        "{}://{}",
        parsed.scheme(),
        &parsed[url::Position::BeforeHost..url::Position::BeforePath]
    ))
}

/// Built before publication. Clones share the bounded transport cache.
#[derive(Default)]
pub struct Network {
    pub(crate) clients: ClientPool,
    defaults: NetworkBinding,
    profiles: BTreeMap<String, (ClientProfile, Option<ProxyConfig>)>,
    pub(crate) forward_headers: Vec<String>,
}

impl Network {
    pub(crate) async fn compile(
        doc: &Document,
        previous: Option<&Snapshot>,
        vault: &Credentials,
    ) -> Result<Arc<Self>> {
        let settings = &doc.network;
        let valid = |id: &str| !id.is_empty() && id.trim() == id;
        let check = |binding: &NetworkBinding| {
            if let Some(name) = &binding.profile
                && name != "channel"
                && !settings.profiles.contains_key(name)
            {
                return Err(invalid("network.profile", "unknown client profile"));
            }
            Ok(())
        };
        check(&settings.defaults)?;
        for binding in doc.mcp_servers.iter().filter_map(|s| s.network.as_ref()) {
            check(binding)?;
        }
        for p in &doc.providers {
            for binding in p
                .network
                .iter()
                .chain(p.credentials.iter().filter_map(|c| c.network.as_ref()))
            {
                check(binding)?;
            }
        }
        if let Some(old) = previous
            && old.document.network == *settings
            && old.network.forward_headers == doc.clients.forward_headers
        {
            return Ok(old.network.clone());
        }
        let clients = match previous {
            Some(old)
                if old.document.network.max_clients == settings.max_clients
                    && old.document.network.client_idle_secs == settings.client_idle_secs =>
            {
                old.network.clients.clone()
            }
            _ => ClientPool::new(
                settings.max_clients.get().into(),
                Duration::from_secs(settings.client_idle_secs.get().into()),
            )
            .map_err(|_| invalid("network", "invalid pool limits"))?,
        };
        let mut profiles = BTreeMap::new();
        for (name, profile) in &settings.profiles {
            if !valid(name) || name == "channel" {
                return Err(invalid(
                    "network.profiles",
                    "invalid or reserved client profile name",
                ));
            }
            let proxy = match &profile.proxy {
                None => None,
                Some(ClientProxy::Direct) => Some(ProxyConfig::Direct),
                Some(ClientProxy::System) => Some(ProxyConfig::System),
                Some(ClientProxy::Explicit(reference)) => Some(ProxyConfig::Explicit {
                    url: vault.proxy_url(reference).await?,
                }),
            };
            let mut config = ConnectionConfig::default();
            if let Some(value) = &proxy {
                config.proxy = value.clone();
            }
            profile.apply(&mut config)?;
            clients.get(&config).await.map_err(|_| {
                invalid(
                    format!("network.profiles.{name}"),
                    "could not construct HTTP client",
                )
            })?;
            profiles.insert(name.clone(), (profile.clone(), proxy));
        }
        Ok(Arc::new(Self {
            clients,
            defaults: settings.defaults.clone(),
            profiles,
            forward_headers: doc.clients.forward_headers.clone(),
        }))
    }

    pub(crate) fn connection(
        &self,
        base: &ConnectionConfig,
        provider: Option<&Provider>,
        credential: Option<&NetworkBinding>,
    ) -> Result<ConnectionConfig> {
        let bindings = [
            credential,
            provider.and_then(|p| p.network.as_ref()),
            Some(&self.defaults),
        ];
        let mut config = base.clone();
        if let Some(name) = bindings.iter().flatten().find_map(|b| b.profile.as_deref())
            && name != "channel"
        {
            let (profile, proxy) = self
                .profiles
                .get(name)
                .ok_or_else(|| invalid("network.profile", "unknown client profile"))?;
            profile.apply(&mut config)?;
            if let Some(value) = proxy {
                config.proxy = value.clone();
            }
        }
        Ok(config)
    }
}

impl Snapshot {
    pub(crate) fn connection(
        &self,
        base: &ConnectionConfig,
        provider_id: &str,
        credential_id: &str,
        setup: Option<&NetworkBinding>,
    ) -> Result<ConnectionConfig> {
        let provider = self.document.providers.iter().find(|p| p.id == provider_id);
        let credential =
            provider.and_then(|p| p.credentials.iter().find(|c| c.id == credential_id));
        // An unpublished provider can already sign in or list models. Once
        // published, only its active bindings may choose the transport.
        let binding = match provider {
            Some(_) => credential.and_then(|c| c.network.as_ref()),
            None => setup,
        };
        self.network.connection(base, provider, binding)
    }
}

impl Document {
    /// v4 imports and older revisions chose the two settings independently.
    /// Preserve each effective pair as one client before publishing or displaying it.
    pub(crate) fn merge_network_bindings(&mut self) -> Result<()> {
        let network = &mut self.network;
        if network.proxies.is_empty()
            && network.defaults.proxy.is_none()
            && self.providers.iter().all(|p| {
                p.network
                    .iter()
                    .chain(p.credentials.iter().filter_map(|c| c.network.as_ref()))
                    .all(|b| b.proxy.is_none())
            })
            && self
                .mcp_servers
                .iter()
                .all(|s| s.network.iter().all(|b| b.proxy.is_none()))
        {
            return Ok(());
        }
        let proxies = std::mem::take(&mut network.proxies);
        let mut clients = BTreeMap::new();
        let mut combine = |binding: &mut NetworkBinding, parent: &NetworkBinding| -> Result<()> {
            let base = binding.profile.as_ref().or(parent.profile.as_ref());
            let Some(proxy) = binding.proxy.as_ref().or(parent.proxy.as_ref()) else {
                return Ok(());
            };
            let key = (base.cloned(), proxy.clone());
            let name = if let Some(name) = clients.get(&key) {
                String::clone(name)
            } else {
                let mut profile = match base.map(String::as_str) {
                    None | Some("channel") => ClientProfile::default(),
                    Some(name) => network
                        .profiles
                        .get(name)
                        .ok_or_else(|| invalid("network.profile", "unknown client profile"))?
                        .clone(),
                };
                profile.proxy = Some(match proxy.as_str() {
                    "direct" => ClientProxy::Direct,
                    "system" => ClientProxy::System,
                    name => ClientProxy::Explicit(
                        proxies
                            .get(name)
                            .ok_or_else(|| invalid("network.proxy", "unknown proxy"))?
                            .clone(),
                    ),
                });
                let label = base.map_or_else(|| proxy.clone(), |name| format!("{name} · {proxy}"));
                let mut name = label.clone();
                let mut i = 2;
                while name == "channel" || network.profiles.contains_key(&name) {
                    name = format!("{label} {i}");
                    i += 1;
                }
                network.profiles.insert(name.clone(), profile);
                clients.insert(key, name.clone());
                name
            };
            binding.profile = Some(name);
            binding.proxy = None;
            Ok(())
        };
        let defaults = network.defaults.clone();
        combine(&mut network.defaults, &NetworkBinding::default())?;
        for provider in &mut self.providers {
            let mut inherited = defaults.clone();
            if let Some(binding) = &mut provider.network {
                inherited.profile = binding.profile.clone().or(inherited.profile);
                inherited.proxy = binding.proxy.clone().or(inherited.proxy);
                combine(binding, &defaults)?;
            }
            for binding in provider
                .credentials
                .iter_mut()
                .filter_map(|c| c.network.as_mut())
            {
                combine(binding, &inherited)?;
            }
        }
        for server in &mut self.mcp_servers {
            if let Some(binding) = &mut server.network {
                combine(binding, &defaults)?;
            }
        }
        // Keep saved proxies that did not have any consumers yet.
        for (name, reference) in proxies {
            if !clients.keys().any(|(_, proxy)| proxy == &name) {
                let mut label = name.clone();
                let mut suffix = 2;
                while network.profiles.contains_key(&label) || label == "channel" {
                    label = format!("{name} {suffix}");
                    suffix += 1;
                }
                network.profiles.insert(
                    label,
                    ClientProfile {
                        proxy: Some(ClientProxy::Explicit(reference)),
                        ..Default::default()
                    },
                );
            }
        }
        Ok(())
    }
}
