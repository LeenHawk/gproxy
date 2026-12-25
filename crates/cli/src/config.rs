//! Host settings: an optional TOML or JSON file, then `GPMUX_*` variables.
use crate::Result;
use gpmux::{
    oauth::Client,
    standard::{OpenAiApi, Profile, Services},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    /// Relative paths are resolved against the configuration file.
    pub data_dir: PathBuf,
    /// The address clients use, without the `/v1` suffix.
    pub public_url: Option<String>,
    pub database_url: Option<String>,
    pub redis_url: Option<String>,
    /// Published once, when the database is new.
    pub providers: Vec<Provider>,
    /// Each OAuth client is imported once. The database owns it afterwards.
    pub oauth_clients: Vec<Client>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    /// Also names its profile and its credential.
    pub id: String,
    pub channel: String,
    /// Accepted from older files. Becomes `operation_routes` of the provider.
    #[serde(default)]
    pub openai_api: OpenAiApi,
    #[serde(default)]
    pub services: Services,
    #[serde(default)]
    pub base_url: String,
    pub channel_config: Option<serde_json::Map<String, serde_json::Value>>,
    /// The only address its OAuth refresh token is ever sent to.
    pub token_url: Option<String>,
    /// The variable holding the upstream key or OAuth JSON.
    pub api_key_env: String,
    /// Native model by public model.
    pub models: BTreeMap<String, String>,
    #[serde(default)]
    pub websocket: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: (Ipv4Addr::LOCALHOST, 8787).into(),
            data_dir: "gpmux-data".into(),
            public_url: None,
            database_url: None,
            redis_url: None,
            providers: Vec::new(),
            oauth_clients: Vec::new(),
        }
    }
}

fn var(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value).filter(|value| !value.is_empty())),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!("{name} is not valid UTF-8").into()),
    }
}

impl Config {
    /// An explicit file must exist. `gpmux.toml` is used only if present.
    pub fn load(explicit: Option<PathBuf>) -> Result<Self> {
        let path = match explicit {
            Some(path) => Some(path),
            None => var("GPMUX_CONFIG")?.map(PathBuf::from).or_else(|| {
                let default = PathBuf::from("gpmux.toml");
                default.exists().then_some(default)
            }),
        };
        Self::resolve(path, Self::default())
    }

    /// Launching from a file manager must never pick up a gpmux.toml from
    /// its working directory. An explicit user configuration still wins.
    pub fn desktop(dir: &Path) -> Result<Self> {
        let file = dir.join("gpmux.toml");
        let path = var("GPMUX_CONFIG")?
            .map(PathBuf::from)
            .or_else(|| file.exists().then_some(file));
        Self::resolve(
            path,
            Self {
                data_dir: dir.join("gpmux-data"),
                ..Default::default()
            },
        )
    }

    fn resolve(path: Option<PathBuf>, defaults: Self) -> Result<Self> {
        let mut config = match &path {
            Some(path) => Self::read(path)?,
            None => defaults,
        };
        if let Some(value) = var("GPMUX_LISTEN")? {
            config.listen = value.parse().map_err(|_| "GPMUX_LISTEN must be IP:port")?;
        }
        if let Some(value) = var("GPMUX_DATA_DIR")? {
            config.data_dir = value.into();
        }
        config.public_url = var("GPMUX_PUBLIC_URL")?.or(config.public_url).map(|url| {
            let url = url.trim_end_matches('/');
            url.strip_suffix("/v1").unwrap_or(url).to_owned()
        });
        config.database_url = var("GPMUX_DATABASE_URL")?.or(config.database_url);
        config.redis_url = var("GPMUX_REDIS_URL")?.or(config.redis_url);
        config.check()?;
        Ok(config)
    }

    fn read(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        // Parser messages quote the input, which may hold database passwords.
        let mut config: Self = if path.extension().is_some_and(|e| e == "json") {
            serde_json::from_str(&text).map_err(|e| {
                format!(
                    "invalid {} at line {} column {}",
                    path.display(),
                    e.line(),
                    e.column()
                )
            })?
        } else {
            toml::from_str(&text).map_err(|e: toml::de::Error| {
                let end = e.span().map_or(0, |span| span.start);
                let line = 1 + text.bytes().take(end).filter(|&b| b == b'\n').count();
                format!("invalid {} at line {line}", path.display())
            })?
        };
        if let Some(parent) = path.parent() {
            config.data_dir = parent.join(&config.data_dir);
        }
        Ok(config)
    }

    fn check(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for provider in &self.providers {
            let id = &provider.id;
            if id.is_empty() || !ids.insert(id) {
                return Err(format!("provider id {id:?} is empty or already used").into());
            }

            if !gpmux::channel::builtin::available(&provider.channel) {
                return Err(format!("provider {id}: unknown channel, see gpmux channels").into());
            }
            if provider.models.is_empty() {
                return Err(format!("provider {id}: models is empty").into());
            }
        }
        let mut clients = HashSet::new();
        for client in &self.oauth_clients {
            client
                .validate()
                .map_err(|e| format!("oauth client {:?}: {e}", client.id))?;
            if !clients.insert(&client.id) {
                return Err(format!("oauth client {:?} is listed twice", client.id).into());
            }
        }
        if let Some(url) = &self.public_url {
            let valid = url::Url::parse(url).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            });
            if !valid {
                return Err("public_url must be a plain HTTP(S) URL".into());
            }
        } else if !self.listen.ip().is_loopback() {
            return Err("set public_url when listening beyond loopback".into());
        }
        Ok(())
    }

    pub fn profiles(&self) -> BTreeMap<String, Profile> {
        let mut profiles = BTreeMap::new();
        for provider in &self.providers {
            let profile = Profile {
                base_url: provider.base_url.clone(),
                channel: provider.channel.clone(),
                channel_config: provider.channel_config.clone(),
                openai_api: provider.openai_api,
                services: provider.services,
                websocket: provider.websocket,
                token_url: provider.token_url.clone(),
                ..Default::default()
            };
            profiles.insert(provider.id.clone(), profile);
        }
        profiles
    }
}
