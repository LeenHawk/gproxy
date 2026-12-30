//! Host settings: an optional TOML or JSON file, then variables and flags.
use crate::{
    Result,
    args::{self, Options, flag, interval, list, text},
    secrets,
};
use gproxy::{
    oauth::Client,
    standard::{OpenAiApi, Profile, Services},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub host: IpAddr,
    pub port: u16,
    /// Relative paths are resolved against the configuration file.
    pub data_dir: PathBuf,
    /// The address clients use, without the `/v1` suffix.
    pub public_base_url: Option<String>,
    /// PostgreSQL, or a SQLite file relative to `data_dir`.
    pub dsn: Option<String>,
    pub redis_url: Option<String>,
    /// Relative to `data_dir`.
    pub file_storage_dir: Option<PathBuf>,
    /// Published once, when the database is new.
    pub cors_origins: Vec<String>,
    /// Published once, when the database is new.
    pub trusted_proxies: Vec<String>,
    /// Holds files, logged media and vocabularies instead of `data_dir`.
    pub s3: Option<S3>,
    /// Serve HTTPS with a certificate of Let's Encrypt.
    #[cfg(feature = "tls")]
    pub tls: Option<crate::tls::Settings>,
    /// Published once, when the database is new.
    pub providers: Vec<Provider>,
    /// Each OAuth client is imported once. The database owns it afterwards.
    pub oauth_clients: Vec<Client>,
    #[serde(skip)]
    pub master_key: secrets::Given,
    #[serde(skip)]
    pub admin: Admin,
    #[serde(skip)]
    pub update_channel: Option<String>,
    /// None if nothing looks for updates.
    #[serde(skip)]
    pub update_check_interval: Option<Duration>,
    #[serde(skip)]
    pub update_automatic: bool,
    #[serde(skip)]
    pub update_manifest_url: Option<String>,
    #[serde(skip)]
    pub update_restart: Restart,
    #[serde(skip)]
    pub console: bool,
}

/// How the gateway restarts on request and after an automatic update.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Restart {
    #[default]
    Again,
    /// Exit with code 42 for a supervisor to start it.
    Supervisor,
    Never,
}

impl Restart {
    fn parse(name: Option<&str>) -> Result<Self> {
        match name.map(str::to_ascii_lowercase).as_deref() {
            None | Some("re-exec" | "reexec") => Ok(Self::Again),
            Some("supervisor") => Ok(Self::Supervisor),
            Some("none") => Ok(Self::Never),
            Some(_) => Err("update-restart must be re-exec, supervisor or none".into()),
        }
    }
}

#[derive(Clone, Default)]
pub struct Admin {
    pub user: Option<String>,
    pub password: Option<String>,
    pub api_key: Option<String>,
    pub token: Option<String>,
}

#[derive(Clone, Deserialize)]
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

#[derive(Clone, Default, Deserialize)]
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
    fn merge(file: Option<Self>, options: args::S3) -> Result<Option<Self>> {
        let file = file.unwrap_or_default();
        let s3 = Self {
            bucket: text(options.s3_bucket).unwrap_or(file.bucket),
            prefix: text(options.s3_prefix).unwrap_or(file.prefix),
            endpoint: text(options.s3_endpoint).or(file.endpoint),
            region: text(options.s3_region).or(file.region),
            access_key_id: text(options.s3_access_key_id).or(file.access_key_id),
            secret_access_key: text(options.s3_secret_access_key).or(file.secret_access_key),
        };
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
            host: Ipv4Addr::LOCALHOST.into(),
            port: 8787,
            data_dir: "data".into(),
            public_base_url: None,
            dsn: None,
            redis_url: None,
            file_storage_dir: None,
            cors_origins: Vec::new(),
            trusted_proxies: Vec::new(),
            s3: None,
            #[cfg(feature = "tls")]
            tls: None,
            providers: Vec::new(),
            oauth_clients: Vec::new(),
            master_key: Default::default(),
            admin: Default::default(),
            update_channel: None,
            update_check_interval: None,
            update_automatic: false,
            update_manifest_url: None,
            update_restart: Restart::default(),
            console: true,
        }
    }
}

const MYSQL: &str = "v5 does not run on MySQL. Copy the v4 database to SQLite with \
    `gproxy migrate --from mysql://... --to DIR`, or to PostgreSQL with --database as well. \
    Then remove the MySQL settings and start `gproxy serve -c DIR/gproxy.toml`";

/// `--persistence` can only confirm what the DSN names.
fn backend(persistence: Option<&str>, dsn: Option<&str>) -> Result<()> {
    let scheme = dsn.and_then(|dsn| Some(dsn.split_once("://")?.0));
    if scheme == Some("mysql") || persistence.is_some_and(|name| name.eq_ignore_ascii_case("mysql"))
    {
        return Err(MYSQL.into());
    }
    let postgres = matches!(scheme, Some("postgres" | "postgresql"));
    if !postgres && !matches!(scheme, None | Some("sqlite")) {
        return Err("dsn must name a PostgreSQL or SQLite database".into());
    }
    match persistence.map(str::to_ascii_lowercase).as_deref() {
        None => Ok(()),
        Some("sqlite" | "db") if !postgres => Ok(()),
        Some("postgres" | "postgresql") if postgres => Ok(()),
        Some("sqlite" | "db" | "postgres" | "postgresql") => {
            Err("persistence does not match dsn".into())
        }
        Some(_) => Err("persistence must be sqlite or postgres".into()),
    }
}

pub fn without_version(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    url.strip_suffix("/v1").unwrap_or(url).to_owned()
}

impl Config {
    /// An explicit file must exist. `gproxy.toml` is used only if present.
    pub fn load(options: Options) -> Result<Self> {
        let default = PathBuf::from("gproxy.toml");
        let default = default.exists().then_some(default);
        Self::resolve(options, default, Self::default())
    }

    /// Launching from a file manager must never pick up a gproxy.toml from
    /// its working directory. An explicit user configuration still wins.
    pub fn desktop(options: Options, dir: &Path) -> Result<Self> {
        let file = dir.join("gproxy.toml");
        let defaults = Self {
            data_dir: dir.join("data"),
            ..Default::default()
        };
        Self::resolve(options, file.exists().then_some(file), defaults)
    }

    fn resolve(options: Options, file: Option<PathBuf>, defaults: Self) -> Result<Self> {
        let mut config = match text(options.config).map(PathBuf::from).or(file) {
            Some(path) => Self::read(&path)?,
            None => defaults,
        };
        if let Some(host) = text(options.host) {
            config.host = host.parse().map_err(|_| "host must be an IP address")?;
        }
        if let Some(port) = text(options.port) {
            config.port = port.parse().map_err(|_| "port must be a number to 65535")?;
        }
        if let Some(dir) = text(options.data_dir) {
            config.data_dir = dir.into();
        }
        config.public_base_url = text(options.public_base_url)
            .or(config.public_base_url)
            .map(|url| without_version(&url));
        config.dsn = text(options.dsn).or(config.dsn);
        backend(text(options.persistence).as_deref(), config.dsn.as_deref())?;
        config.redis_url = text(options.redis_url).or(config.redis_url);
        let files = text(options.file_storage_dir).map(PathBuf::from);
        config.file_storage_dir = files.or(config.file_storage_dir);
        config.s3 = S3::merge(config.s3, options.s3)?;
        #[cfg(feature = "tls")]
        {
            config.tls = crate::tls::merge(config.tls, options.tls)?;
        }
        config.cors_origins = list(options.cors_origins).unwrap_or(config.cors_origins);
        config.trusted_proxies = list(options.trusted_proxies).unwrap_or(config.trusted_proxies);
        config.master_key = secrets::Given::new(
            text(options.master_key),
            text(options.master_key_next),
            flag(options.master_key_rotate, "master-key-rotate")?.unwrap_or(false),
        )?;
        config.admin = Admin {
            user: text(options.admin_user),
            password: options.admin_password.filter(|text| !text.is_empty()),
            api_key: text(options.admin_api_key),
            token: text(options.admin_token),
        };
        config.update_channel = text(options.update_channel);
        config.update_check_interval = interval(
            options.update_check_interval,
            6 * 60 * 60,
            "update-check-interval",
        )?;
        config.update_automatic =
            flag(options.update_automatic, "update-automatic")?.unwrap_or(false);
        config.update_manifest_url = text(options.update_manifest_url);
        config.update_restart = Restart::parse(text(options.update_restart).as_deref())?;
        config.console = flag(options.console, "console")?.unwrap_or(true);
        config.check()?;
        Ok(config)
    }

    /// The address clients use if nothing else is configured.
    pub fn tls_url(&self) -> Option<String> {
        #[cfg(feature = "tls")]
        return self.tls.as_ref()?.url(self.port);
        #[cfg(not(feature = "tls"))]
        None
    }

    pub fn listen(&self) -> SocketAddr {
        (self.host, self.port).into()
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
            #[cfg(feature = "tls")]
            if let Some(tls) = &mut config.tls {
                for path in [&mut tls.cert, &mut tls.key].into_iter().flatten() {
                    *path = parent.join(&path);
                }
            }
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

            if !gproxy::channel::builtin::available(&provider.channel) {
                return Err(format!("provider {id}: unknown channel, see gproxy channels").into());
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
            .public_base_url
            .as_deref()
            .is_some_and(|url| !gproxy::config::is_public_url(url))
        {
            return Err("public_base_url must be a plain HTTP(S) URL".into());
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
