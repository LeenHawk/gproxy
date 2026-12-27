//! Host settings: an optional TOML or JSON file, then `GYRCORA_*` variables.
use crate::Result;
use gyrcora::{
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
    /// Holds files, logged media and vocabularies instead of `data_dir`.
    pub s3: Option<S3>,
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

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct S3 {
    pub bucket: String,
    /// AWS if left out.
    pub endpoint: Option<String>,
    pub region: Option<String>,
    /// A directory in the bucket, so that others can use it too.
    pub prefix: String,
    /// Without keys the usual AWS variables, files and roles apply.
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
}

impl S3 {
    fn from_env(file: Option<Self>) -> Result<Option<Self>> {
        let mut s3 = file.unwrap_or_default();
        if let Some(value) = var("GYRCORA_S3_BUCKET")? {
            s3.bucket = value;
        }
        if let Some(value) = var("GYRCORA_S3_PREFIX")? {
            s3.prefix = value;
        }
        s3.endpoint = var("GYRCORA_S3_ENDPOINT")?.or(s3.endpoint);
        s3.region = var("GYRCORA_S3_REGION")?.or(s3.region);
        s3.access_key_id = var("GYRCORA_S3_ACCESS_KEY_ID")?.or(s3.access_key_id);
        s3.secret_access_key = var("GYRCORA_S3_SECRET_ACCESS_KEY")?.or(s3.secret_access_key);
        if s3.bucket.is_empty() {
            let set = s3.endpoint.is_some() || s3.access_key_id.is_some();
            return match set {
                true => Err("s3 needs a bucket".into()),
                false => Ok(None),
            };
        }
        if s3.access_key_id.is_some() != s3.secret_access_key.is_some() {
            return Err("s3 needs both access_key_id and secret_access_key, or neither".into());
        }
        Ok(Some(s3))
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: (Ipv4Addr::LOCALHOST, 8787).into(),
            data_dir: "gyrcora-data".into(),
            public_url: None,
            database_url: None,
            redis_url: None,
            s3: None,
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

pub fn without_version(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    url.strip_suffix("/v1").unwrap_or(url).to_owned()
}

impl Config {
    /// An explicit file must exist. `gyrcora.toml` is used only if present.
    pub fn load(explicit: Option<PathBuf>) -> Result<Self> {
        let path = match explicit {
            Some(path) => Some(path),
            None => var("GYRCORA_CONFIG")?.map(PathBuf::from).or_else(|| {
                let default = PathBuf::from("gyrcora.toml");
                default.exists().then_some(default)
            }),
        };
        Self::resolve(path, Self::default())
    }

    /// Launching from a file manager must never pick up a gyrcora.toml from
    /// its working directory. An explicit user configuration still wins.
    pub fn desktop(dir: &Path) -> Result<Self> {
        let file = dir.join("gyrcora.toml");
        let path = var("GYRCORA_CONFIG")?
            .map(PathBuf::from)
            .or_else(|| file.exists().then_some(file));
        Self::resolve(
            path,
            Self {
                data_dir: dir.join("gyrcora-data"),
                ..Default::default()
            },
        )
    }

    fn resolve(path: Option<PathBuf>, defaults: Self) -> Result<Self> {
        let mut config = match &path {
            Some(path) => Self::read(path)?,
            None => defaults,
        };
        if let Some(value) = var("GYRCORA_LISTEN")? {
            config.listen = value
                .parse()
                .map_err(|_| "GYRCORA_LISTEN must be IP:port")?;
        }
        if let Some(value) = var("GYRCORA_DATA_DIR")? {
            config.data_dir = value.into();
        }
        config.public_url = var("GYRCORA_PUBLIC_URL")?
            .or(config.public_url)
            .map(|url| without_version(&url));
        config.database_url = var("GYRCORA_DATABASE_URL")?.or(config.database_url);
        config.redis_url = var("GYRCORA_REDIS_URL")?.or(config.redis_url);
        config.s3 = S3::from_env(config.s3)?;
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

            if !gyrcora::channel::builtin::available(&provider.channel) {
                return Err(format!("provider {id}: unknown channel, see gyrcora channels").into());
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
        if self
            .public_url
            .as_deref()
            .is_some_and(|url| !gyrcora::config::is_public_url(url))
        {
            return Err("public_url must be a plain HTTP(S) URL".into());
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
