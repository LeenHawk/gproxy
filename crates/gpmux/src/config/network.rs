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
    pub proxies: BTreeMap<String, ProxyRef>,
    pub profiles: BTreeMap<String, ClientProfile>,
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

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct ClientProfile {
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
                && fingerprint.headers.is_some()
            {
                return Err(invalid(
                    "network.profiles",
                    "configure headers in encrypted provider settings",
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn proxy_address(url: &str) -> Result<String> {
    let error = || {
        invalid(
            "url",
            "expected an HTTP(S) or SOCKS5 proxy URL without a path, query or fragment",
        )
    };
    let parsed = url::Url::parse(url).map_err(|_| error())?;
    if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h")
        || !parsed.has_host()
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
    proxies: BTreeMap<String, ProxyConfig>,
    profiles: BTreeMap<String, ClientProfile>,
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
            if let Some(name) = &binding.proxy
                && !matches!(name.as_str(), "direct" | "system")
                && !settings.proxies.contains_key(name)
            {
                return Err(invalid("network.proxy", "unknown proxy"));
            }
            if let Some(name) = &binding.profile
                && name != "channel"
                && !settings.profiles.contains_key(name)
            {
                return Err(invalid("network.profile", "unknown client profile"));
            }
            Ok(())
        };
        check(&settings.defaults)?;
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
        let mut proxies = BTreeMap::new();
        for (name, reference) in &settings.proxies {
            if !valid(name) || matches!(name.as_str(), "direct" | "system") {
                return Err(invalid("network.proxies", "invalid or reserved proxy name"));
            }
            let url = vault.proxy_url(reference).await?;
            proxies.insert(name.clone(), ProxyConfig::Explicit { url });
        }
        for (name, profile) in &settings.profiles {
            if !valid(name) || name == "channel" {
                return Err(invalid(
                    "network.profiles",
                    "invalid or reserved client profile name",
                ));
            }
            let mut config = ConnectionConfig::default();
            profile.apply(&mut config)?;
            clients.get(&config).await.map_err(|_| {
                invalid(
                    format!("network.profiles.{name}"),
                    "could not construct HTTP client",
                )
            })?;
        }
        Ok(Arc::new(Self {
            clients,
            defaults: settings.defaults.clone(),
            proxies,
            profiles: settings.profiles.clone(),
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
            self.profiles
                .get(name)
                .ok_or_else(|| invalid("network.profile", "unknown client profile"))?
                .apply(&mut config)?;
        }
        if let Some(proxy) = bindings.iter().flatten().find_map(|b| b.proxy.as_deref()) {
            config.proxy = match proxy {
                "direct" => ProxyConfig::Direct,
                "system" => ProxyConfig::System,
                name => self
                    .proxies
                    .get(name)
                    .ok_or_else(|| invalid("network.proxy", "unknown proxy"))?
                    .clone(),
            };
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
