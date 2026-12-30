//! Provider connection settings are encrypted in the store. A draft references
//! an immutable revision, so an unpublished one changes nothing. Publishing
//! deletes the revisions it replaces.
mod transfer;
pub use transfer::{ImportChanges, ImportConfiguration, ImportPreview, ImportResult};

use super::seal::profile_scope;
use super::{
    Bound, Channels, CredentialError, Profile, Services,
    credentials::{abandoned_before, now_ms},
    endpoints,
};
use crate::{channel::builtin, config::Document, management::ManagementError as Error};
use arc_swap::ArcSwap;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};
use tokio::sync::Mutex;

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum SettingValue {
    Text(String),
    Integer(i64),
    Flag(bool),
    List(Vec<String>),
    Map(BTreeMap<String, String>),
    Groups(BTreeMap<String, Vec<String>>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS),ts(optional_fields=nullable))]
pub struct SaveProfile {
    pub provider_id: String,
    pub source: Option<String>,
    pub channel: String,
    pub credential_ids: Vec<String>,
    pub base_url: Option<String>,
    /// Full URLs by operation key. Omitted URLs keep the previous ones.
    #[serde(default)]
    pub endpoints: Option<BTreeMap<String, String>>,
    /// Omitted keeps the previous URL, null removes it.
    #[serde(default, deserialize_with = "present")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub token_url: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[cfg_attr(feature = "ts", ts(as = "Option<crate::config::NetworkBinding>"))]
    pub setup_network: Option<Option<crate::config::NetworkBinding>>,
    #[serde(default)]
    pub websocket: bool,
    #[serde(default)]
    pub services: Services,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingValue>,
    #[serde(default)]
    pub advanced: BTreeMap<String, Value>,
    /// Masked values survive an edit unless explicitly removed here.
    #[serde(default)]
    pub clear: Vec<String>,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProfileView {
    provider_id: String,
    name: String,
    channel: String,
    credential_ids: Vec<String>,
    base_url: Option<String>,
    endpoints: BTreeMap<String, String>,
    token_url: Option<String>,
    /// Credentials are plain keys or OAuth JSON instead of vendor accounts.
    generic: bool,
    setup_network: Option<crate::config::NetworkBinding>,
    websocket: bool,
    services: Services,
    settings: BTreeMap<String, SettingValue>,
    advanced: BTreeMap<String, Value>,
    redacted: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    name: String,
    // A seed uses its provider ID as the original revision name.
    provider_id: Option<String>,
    profile: Profile,
}

#[derive(Clone)]
struct Snapshot {
    revision: i64,
    entries: BTreeMap<String, Arc<Bound>>,
}

pub(super) struct Registry {
    current: ArcSwap<Snapshot>,
    update: Mutex<()>,
}

impl Registry {
    pub fn new(entries: BTreeMap<String, Arc<Bound>>) -> Self {
        Self {
            current: ArcSwap::from_pointee(Snapshot {
                revision: 0,
                entries,
            }),
            update: Mutex::new(()),
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<Bound>> {
        self.current.load().entries.get(name).cloned()
    }
}

fn invalid(field: &str, reason: &str) -> Error {
    Error::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

// This prefix cannot coincide with make_scope() for a credential.
impl Snapshot {
    fn insert(&mut self, revision: i64, saved: Saved) -> Result<String> {
        let name = saved.name;
        let endpoints = endpoints::compile(&saved.profile.endpoints)
            .map_err(|(key, reason)| invalid(&format!("endpoints.{key}"), reason))?;
        let mut bound =
            Bound::compile(&name, saved.profile, endpoints).map_err(|e| invalid("profile", e))?;
        bound.provider_id = saved.provider_id.unwrap_or_else(|| name.clone());
        bound.revision = revision;
        for other in self.entries.values() {
            if !bound.credential_ids.is_disjoint(&other.credential_ids)
                && (other.provider_id != bound.provider_id || other.channel != bound.channel)
            {
                return Err(invalid(
                    "credential_ids",
                    "a credential is owned by a different provider or channel type",
                ));
            }
        }
        if self.entries.contains_key(&name) {
            return Err(invalid("profile", "duplicate connection revision"));
        }
        self.entries.insert(name.clone(), Arc::new(bound));
        self.revision = revision;
        Ok(name)
    }
}

impl Channels {
    /// Fetch only new revisions. The primary key arbitrates concurrent writes
    /// from different gateway processes that saw the same credential owners.
    async fn sync_profiles(&self) -> Result<()> {
        let current = self.profiles.current.load_full();
        let rows = self
            .credentials
            .store()
            .channel_profiles_after(current.revision)
            .await?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut next = (*current).clone();
        for (revision, sealed) in rows {
            let plain = self
                .credentials
                .open_bytes(profile_scope(revision).as_bytes(), &sealed)
                .map_err(|_| Error::Unavailable)?;
            let saved = serde_json::from_slice(&plain).map_err(|_| Error::Unavailable)?;
            next.insert(revision, saved)?;
        }
        self.profiles.current.store(Arc::new(next));
        Ok(())
    }

    pub async fn load_profiles(&self) -> Result<()> {
        let _guard = self.profiles.update.lock().await;
        self.sync_profiles().await
    }

    pub(super) async fn profile(&self, name: &str) -> Result<Arc<Bound>> {
        if let Some(profile) = self.profiles.get(name) {
            return Ok(profile);
        }
        self.load_profiles().await?;
        self.profiles.get(name).ok_or(Error::NotFound)
    }

    /// Under the bootstrap lock, persist file or migration input exactly once.
    /// Subsequent starts resolve the published provider entirely from the store.
    pub async fn seed_profiles(&self, profiles: BTreeMap<String, Profile>) -> Result<()> {
        let _guard = self.profiles.update.lock().await;
        self.sync_profiles().await?;
        for (name, profile) in profiles {
            if self.profiles.get(&name).is_none() {
                self.persist(Saved {
                    provider_id: None,
                    name,
                    profile,
                })
                .await?;
            }
        }
        Ok(())
    }

    pub async fn profiles(&self) -> Result<Vec<ProfileView>> {
        self.load_profiles().await?;
        Ok(self
            .profiles
            .current
            .load()
            .entries
            .iter()
            .map(|(name, bound)| bound.view(name))
            .collect())
    }

    pub async fn save_profile(&self, request: SaveProfile) -> Result<ProfileView> {
        let _guard = self.profiles.update.lock().await;
        self.sync_profiles().await?;
        let current = self.profiles.current.load_full();
        let revision = current.revision + 1;
        let source = request
            .source
            .as_deref()
            .map(|name| current.entries.get(name).ok_or(Error::NotFound))
            .transpose()?;
        if request.provider_id.trim().is_empty() {
            return Err(invalid("provider_id", "a provider ID is required"));
        }
        if let Some(old) = source
            && (old.provider_id != request.provider_id || old.channel != request.channel)
        {
            return Err(invalid(
                "channel",
                "the provider and its channel type cannot change",
            ));
        }
        let owner = request.provider_id.clone();
        let profile = request.compile(source.map(Arc::as_ref))?;
        let name = format!("managed-{}-{revision}", profile.channel);
        self.persist(Saved {
            name,
            provider_id: Some(owner),
            profile,
        })
        .await
    }

    /// A copy of the connection that may also use a new credential.
    pub(crate) async fn admit(&self, name: &str, credential: &str) -> Result<String> {
        let _guard = self.profiles.update.lock().await;
        self.sync_profiles().await?;
        let current = self.profiles.current.load_full();
        let source = current.entries.get(name).ok_or(Error::NotFound)?;
        let mut profile = source.profile();
        profile.credential_ids.push(credential.to_owned());
        let saved = self
            .persist(Saved {
                name: format!("managed-{}-{}", profile.channel, current.revision + 1),
                provider_id: Some(source.provider_id.clone()),
                profile,
            })
            .await?;
        Ok(saved.name)
    }

    pub(super) async fn discard_profiles(
        &self,
        previous: Option<&Document>,
        document: &Document,
    ) -> Result<()> {
        let _guard = self.profiles.update.lock().await;
        let used = |document: &Document, name: &str| {
            let mut providers = document.providers.iter();
            providers.any(|provider| provider.profile.as_deref() == Some(name))
        };
        let recent = match previous {
            Some(_) => Vec::new(),
            None => {
                let store = self.credentials.store();
                store.channel_profiles_since(abandoned_before()).await?
            }
        };
        let mut next = (*self.profiles.current.load_full()).clone();
        let mut unused = Vec::new();
        next.entries.retain(|name, bound| {
            let unpublished = match previous {
                Some(old) => !used(old, name),
                None => recent.contains(&bound.revision),
            };
            let keep = used(document, name) || unpublished;
            if !keep {
                unused.push(bound.revision);
            }
            keep
        });
        if unused.is_empty() {
            return Ok(());
        }
        self.credentials
            .store()
            .delete_channel_profiles(&unused)
            .await?;
        self.profiles.current.store(Arc::new(next));
        Ok(())
    }

    async fn persist(&self, saved: Saved) -> Result<ProfileView> {
        let current = self.profiles.current.load_full();
        let revision = current.revision + 1;
        let plain = serde_json::to_vec(&saved).map_err(|_| Error::Unavailable)?;
        let mut next = (*current).clone();
        let name = next.insert(revision, saved)?;
        let bound = &next.entries[&name];
        if bound.vendor.is_some() {
            self.vendor_profile(&name, bound, &self.defaults, &bound.connection)
                .await?;
        }
        let sealed = self
            .credentials
            .seal(profile_scope(revision).as_bytes(), &plain)
            .map_err(|_| Error::Unavailable)?;
        self.credentials
            .store()
            .append_channel_profile(revision, sealed, now_ms() as i64)
            .await?;
        let view = bound.view(&name);
        self.profiles.current.store(Arc::new(next));
        Ok(view)
    }
}

fn sensitive(name: &str, value: &Value) -> bool {
    let key = name.to_ascii_lowercase();
    let name = key.as_str();
    matches!(
        name,
        "headers" | "client_secret" | "quota_api_key" | "cookie" | "password" | "authorization"
    ) || name.ends_with("_secret")
        || name.ends_with("_key")
        || name.ends_with("_token")
        || matches!(
            name,
            "token" | "apikey" | "secret" | "clientsecret" | "api-key"
        )
        || match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| sensitive(key, value)),
            Value::Array(items) => items.iter().any(|value| sensitive("", value)),
            _ => false,
        }
}

impl Bound {
    fn view(&self, name: &str) -> ProfileView {
        let mut credential_ids: Vec<_> = self.credential_ids.iter().cloned().collect();
        credential_ids.sort();
        let mut view = ProfileView {
            provider_id: self.provider_id.clone(),
            name: name.to_owned(),
            channel: self.channel.clone(),
            credential_ids,
            base_url: (!self.base.is_empty()).then(|| self.base.clone()),
            endpoints: self.endpoint_urls.clone(),
            websocket: self.websocket,
            services: self.services,
            token_url: self.token_url.clone(),
            generic: self.vendor.is_none(),
            setup_network: self.setup_network.clone(),
            settings: Default::default(),
            advanced: Default::default(),
            redacted: Vec::new(),
        };
        if let Some(Value::Object(config)) = &self.vendor {
            for (key, value) in config {
                if sensitive(key, value) {
                    view.redacted.push(key.clone());
                } else if let Ok(setting) = serde_json::from_value(value.clone()) {
                    view.settings.insert(key.clone(), setting);
                } else {
                    view.advanced.insert(key.clone(), value.clone());
                }
            }
        }
        view
    }
}

impl SaveProfile {
    fn compile(self, source: Option<&Bound>) -> Result<Profile> {
        if self.credential_ids.is_empty()
            || self.credential_ids.iter().any(|id| id.trim().is_empty())
        {
            return Err(invalid(
                "credential_ids",
                "at least one nonempty credential ID is required",
            ));
        }
        if self.credential_ids.iter().collect::<HashSet<_>>().len() != self.credential_ids.len() {
            return Err(invalid("credential_ids", "duplicate credential ID"));
        }
        let mut settings = Map::new();
        for (key, value) in self.settings {
            settings.insert(
                key,
                serde_json::to_value(value).map_err(|_| Error::Unavailable)?,
            );
        }
        for (key, value) in self.advanced {
            if settings.insert(key, value).is_some() {
                return Err(invalid("advanced", "setting is already in the form"));
            }
        }
        if let Some(Value::Object(previous)) = source.and_then(|b| b.vendor.as_ref()) {
            for (key, value) in previous {
                if sensitive(key, value) && !self.clear.contains(key) && !settings.contains_key(key)
                {
                    settings.insert(key.clone(), value.clone());
                }
            }
        }
        let channel = builtin::catalog()
            .find(|c| c.id == self.channel)
            .ok_or_else(|| invalid("channel", "unknown vendor channel"))?;
        if self.websocket && !channel.capabilities.websocket {
            return Err(invalid(
                "websocket",
                "this channel has no WebSocket operations",
            ));
        }
        // An older connection with the unused switch stays editable.
        if self.websocket
            && self.channel == "custom"
            && !declares_socket(settings.get("dialects"))
            && !source.is_some_and(|old| {
                old.websocket
                    && !declares_socket(old.vendor.as_ref().and_then(|v| v.get("dialects")))
            })
        {
            return Err(invalid(
                "websocket",
                "add openai_responses_websocket to the dialects of this connection",
            ));
        }
        if self.channel == "azure" {
            if self.base_url.as_deref().is_none_or(|s| s.is_empty())
                && settings
                    .get("resource")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                return Err(invalid(
                    "resource",
                    "Azure needs a resource name or a base URL",
                ));
            }
            if settings.contains_key("deployment") && !settings.contains_key("api_version") {
                return Err(invalid(
                    "api_version",
                    "a deployment requires its API version",
                ));
            }
        }
        let token_url = self
            .token_url
            .unwrap_or_else(|| source.and_then(|s| s.token_url.clone()));
        // Without its token URL a generic profile still owns generic credentials.
        let generic = token_url.is_some() || source.is_some_and(|s| s.vendor.is_none());
        if generic && (self.channel != "openai" || !settings.is_empty()) {
            return Err(invalid(
                "token_url",
                "generic OAuth requires OpenAI without vendor settings",
            ));
        }
        if token_url.is_some() && source.is_some_and(|s| s.vendor.is_some()) {
            return Err(invalid(
                "token_url",
                "create a separate provider for generic OAuth credentials",
            ));
        }
        validate(&channel, &settings)?;
        Ok(Profile {
            channel: self.channel,
            base_url: self.base_url.unwrap_or_default(),
            endpoints: self
                .endpoints
                .or_else(|| source.map(|s| s.endpoint_urls.clone()))
                .unwrap_or_default(),
            credential_ids: self.credential_ids,
            websocket: self.websocket,
            openai_api: Default::default(),
            services: self.services,
            channel_config: (!generic).then_some(settings),
            token_url,
            generic,
            setup_network: self
                .setup_network
                .unwrap_or_else(|| source.and_then(|s| s.setup_network.clone())),
        })
    }
}

fn declares_socket(dialects: Option<&Value>) -> bool {
    dialects
        .and_then(Value::as_array)
        .is_some_and(|all| all.iter().any(|d| d == "openai_responses_websocket"))
}

fn validate(channel: &builtin::ChannelDescriptor, settings: &Map<String, Value>) -> Result<()> {
    use builtin::ConfigKeyKind as Kind;
    for key in &channel.config_keys {
        if key.name == "base_url" {
            continue;
        }
        let Some(value) = settings.get(key.name) else {
            if key.required {
                return Err(invalid(key.name, "required setting"));
            }
            continue;
        };
        let choices = builtin::options(key.name);
        let valid = match key.kind {
            Kind::String if !choices.is_empty() => {
                value.as_str().is_some_and(|s| choices.contains(&s))
            }
            Kind::String if key.name == "auth_header" => value
                .as_str()
                .is_some_and(|s| s.parse::<http::HeaderName>().is_ok()),
            Kind::String => value.is_string(),
            Kind::Bool => value.is_boolean(),
            Kind::Integer => value.is_u64(),
            Kind::HeaderList if key.name == "allowed_headers" => {
                value.as_array().is_some_and(|names| {
                    names.iter().all(|v| {
                        v.as_str()
                            .is_some_and(|name| name.parse::<http::HeaderName>().is_ok())
                    })
                })
            }
            Kind::HeaderList => value.as_object().is_some_and(|map| {
                map.iter().all(|(name, v)| {
                    name.parse::<http::HeaderName>().is_ok()
                        && v.as_str()
                            .is_some_and(|text| http::HeaderValue::from_str(text).is_ok())
                })
            }),
            Kind::Json => match key.name {
                "dialects" => value.as_array().is_some_and(|v| {
                    v.iter()
                        .all(|v| v.as_str().is_some_and(|s| choices.contains(&s)))
                }),
                "fallback_models" => value
                    .as_array()
                    .is_some_and(|v| v.len() <= 3 && v.iter().all(Value::is_string)),
                "models" | "api_providers" | "endpoints" => value
                    .as_object()
                    .is_some_and(|m| m.values().all(Value::is_string)),
                "model_providers" => value
                    .as_object()
                    .is_some_and(|m| m.values().all(Value::is_object)),
                "provider" => value.is_object(),
                _ => true,
            },
        };
        if !valid {
            return Err(invalid(key.name, "invalid channel setting"));
        }
    }
    if settings.get("fallback_mode").and_then(Value::as_str) == Some("models")
        && settings
            .get("fallback_models")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    {
        return Err(invalid(
            "fallback_models",
            "select at least one fallback model",
        ));
    }
    Ok(())
}

/// The vendor may contact more than one service during sign-in or a turn.
/// URL overrides use the same trust boundary as the primary destination.
pub(super) fn destinations(settings: &Map<String, Value>) -> Result<()> {
    for (key, value) in settings {
        if key == "endpoints" {
            let paths = value
                .as_object()
                .ok_or_else(|| invalid(key, "expected endpoint map"))?;
            for value in paths.values() {
                let url = value.as_str().ok_or_else(|| invalid(key, "expected URL"))?;
                let (origin, path) = url
                    .split_once("://")
                    .map(|(scheme, rest)| {
                        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
                        (format!("{scheme}://{host}"), path)
                    })
                    .ok_or_else(|| invalid(key, "invalid endpoint URL"))?;
                if origin.contains(['{', '}']) {
                    return Err(invalid(key, "the endpoint host cannot be a template"));
                }
                let path = path
                    .replace("{organization}", "org")
                    .replace("{conversation}", "chat");
                if path.contains(['{', '}']) {
                    return Err(invalid(key, "unknown endpoint placeholder"));
                }
                super::trusted(&format!("{origin}/{path}"))
                    .map_err(|reason| invalid(key, reason))?;
            }
        }
        if key.ends_with("_url")
            || matches!(key.as_str(), "issuer" | "oauth_host" | "sso_start_url")
        {
            let url = value.as_str().ok_or_else(|| invalid(key, "expected URL"))?;
            super::trusted(url).map_err(|e| invalid(key, e))?;
        }
    }
    Ok(())
}
