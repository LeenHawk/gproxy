//! The command line. Every setting is a flag and a `GPROXY_*` variable.
use crate::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(
    name = "gproxy",
    version,
    about = "One gateway in front of many LLM providers"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    #[command(flatten)]
    pub options: Options,
}

#[derive(Subcommand)]
pub enum Command {
    /// Initialize if needed, then serve (default)
    Serve,
    /// Create the data directory, keys and initial configuration
    Init,
    /// Validate the configuration without writing anything
    Check,
    /// Build a new data directory from a v4 database or export
    Migrate(Migrate),
    /// Write the configuration to a file
    Export(Export),
    /// Apply an exported configuration
    Import(Import),
    /// Print the built-in channel catalog as JSON
    Channels,
    /// Check for a new version or replace this executable
    Update(Update),
    /// Print a completion script
    Completions { shell: clap_complete::Shell },
    /// Print the manual page
    Man {
        /// Write it and one page per command to this directory instead
        #[arg(long, value_name = "DIR")]
        out_dir: Option<PathBuf>,
    },
    /// Run the gateway as a service of the current user
    #[command(subcommand)]
    Service(Service),
}

#[derive(Subcommand)]
pub enum Service {
    /// Register the gateway with these settings and start it
    Install {
        /// Linux: also run while the user is signed out
        #[arg(long, env = "GPROXY_AUTOSTART", value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        autostart: Option<String>,
    },
    /// Stop the gateway and remove the service
    Uninstall,
    /// Show what the service manager reports
    Status,
}

/// A v4 export has the configuration only, no users, keys, permissions or
/// usage. Stop v4 first.
#[derive(Args)]
pub struct Migrate {
    /// A v4 SQLite file, the postgres:// or mysql:// URL of v4 or an export. It
    /// is only read
    #[arg(long, value_name = "SOURCE")]
    pub from: String,
    /// Must not exist or must be empty
    #[arg(long, value_name = "DIR")]
    pub to: PathBuf,
    /// Write to this PostgreSQL database instead of SQLite in DIR. It must not
    /// contain v5 tables
    #[arg(long, value_name = "URL")]
    pub database: Option<String>,
    /// The v4 files directory. By default `files` next to a v4 SQLite file
    #[arg(long, value_name = "DIR")]
    pub files: Option<PathBuf>,
    /// Do and check everything, then keep nothing
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Args)]
pub struct Export {
    #[arg(long, short, value_name = "PATH")]
    pub out: PathBuf,
    /// Add credentials, proxy passwords and secret settings, all readable
    #[arg(long)]
    pub include_secrets: bool,
}

#[derive(Args)]
pub struct Import {
    #[arg(long = "in", short, value_name = "PATH")]
    pub input: PathBuf,
    /// `replace` also removes what the file does not contain
    #[arg(long, value_enum, default_value_t = ImportMode::Merge)]
    pub mode: ImportMode,
    /// Only show what changes
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ImportMode {
    Merge,
    Replace,
}

#[derive(Args)]
pub struct Update {
    /// Install nothing
    #[arg(long)]
    pub check: bool,
    /// Only for this run
    #[arg(long, value_name = "CHANNEL")]
    pub channel: Option<String>,
}

/// An empty variable counts as unset, so these are read as text.
#[derive(Args)]
pub struct Options {
    /// TOML or JSON file. Flags and variables override it
    /// [default: gproxy.toml, if present]
    #[arg(long, short, global = true, env = "GPROXY_CONFIG", value_name = "PATH")]
    pub config: Option<String>,
    /// IP address to listen on [default: 127.0.0.1]
    #[arg(long, global = true, env = "GPROXY_HOST", value_name = "ADDRESS")]
    pub host: Option<String>,
    /// [default: 8787]
    #[arg(long, short, global = true, env = "GPROXY_PORT")]
    pub port: Option<String>,
    /// [default: data]
    #[arg(long, global = true, env = "GPROXY_DATA_DIR", value_name = "PATH")]
    pub data_dir: Option<String>,
    /// `sqlite` or `postgres` [default: what --dsn names]
    #[arg(
        long,
        global = true,
        env = "GPROXY_PERSISTENCE",
        value_name = "BACKEND"
    )]
    pub persistence: Option<String>,
    /// postgres://... or a SQLite file, relative to the data directory
    /// [default: gproxy.db]
    #[arg(long, global = true, env = "GPROXY_DSN", hide_env_values = true)]
    pub dsn: Option<String>,
    /// Shared cache, needed by several instances on one database
    #[arg(
        long,
        global = true,
        env = "GPROXY_REDIS_URL",
        value_name = "URL",
        hide_env_values = true
    )]
    pub redis_url: Option<String>,
    /// 64 hexadecimal digits or base64 [default: master.key in the data
    /// directory]
    #[arg(
        long,
        global = true,
        env = "GPROXY_MASTER_KEY",
        value_name = "KEY",
        hide_env_values = true
    )]
    pub master_key: Option<String>,
    /// The key that --master-key-rotate changes to
    #[arg(
        long,
        global = true,
        env = "GPROXY_MASTER_KEY_NEXT",
        value_name = "KEY",
        hide_env_values = true
    )]
    pub master_key_next: Option<String>,
    /// Encrypt everything again with --master-key-next
    #[arg(long, global = true, env = "GPROXY_MASTER_KEY_ROTATE", value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub master_key_rotate: Option<String>,
    /// The address clients use, without /v1
    #[arg(
        long,
        global = true,
        env = "GPROXY_PUBLIC_BASE_URL",
        value_name = "URL"
    )]
    pub public_base_url: Option<String>,
    /// Browser origins that may call the proxy, separated by commas. For a new
    /// database
    #[arg(
        long = "cors-origin",
        global = true,
        env = "GPROXY_CORS_ORIGINS",
        value_name = "ORIGINS"
    )]
    pub cors_origins: Option<String>,
    /// Proxies whose X-Forwarded-For counts, separated by commas. For a new
    /// database
    #[arg(
        long = "trusted-proxy",
        global = true,
        env = "GPROXY_TRUSTED_PROXIES",
        value_name = "ADDRESSES"
    )]
    pub trusted_proxies: Option<String>,
    /// Uploaded files, relative to the data directory [default: files]
    #[arg(
        long,
        global = true,
        env = "GPROXY_FILE_STORAGE_DIR",
        value_name = "PATH"
    )]
    pub file_storage_dir: Option<String>,
    /// Serve the web console [default: true]
    #[arg(long, global = true, env = "GPROXY_CONSOLE", value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub console: Option<String>,
    /// `text` or `json` [default: text]
    #[arg(long, global = true, env = "GPROXY_LOG_FORMAT", value_name = "FORMAT")]
    pub log_format: Option<String>,
    /// In the syntax of RUST_LOG [default: RUST_LOG, then info]
    #[arg(long, global = true, env = "GPROXY_LOG_FILTER", value_name = "FILTER")]
    pub log_filter: Option<String>,
    /// The user --admin-password is for [default: admin]
    #[arg(
        long,
        alias = "user",
        global = true,
        env = "GPROXY_ADMIN_USER",
        value_name = "NAME"
    )]
    pub admin_user: Option<String>,
    /// Set at every start. An unknown user name renames the first administrator
    #[arg(
        long,
        alias = "password",
        global = true,
        env = "GPROXY_ADMIN_PASSWORD",
        value_name = "PASSWORD",
        hide_env_values = true
    )]
    pub admin_password: Option<String>,
    /// The first gateway key of a new database [default: generated]
    #[arg(
        long,
        alias = "api-key",
        global = true,
        env = "GPROXY_BOOTSTRAP_ADMIN_API_KEY",
        value_name = "KEY",
        hide_env_values = true
    )]
    pub admin_api_key: Option<String>,
    /// Management token, at least 32 characters [default: admin.token in the
    /// data directory]
    #[arg(
        long,
        global = true,
        env = "GPROXY_ADMIN_TOKEN",
        value_name = "TOKEN",
        hide_env_values = true
    )]
    pub admin_token: Option<String>,
    /// `release`, `beta`, `dev` or `alpha` [default: the one of this build]
    #[arg(
        long,
        global = true,
        env = "GPROXY_UPDATE_CHANNEL",
        value_name = "CHANNEL"
    )]
    pub update_channel: Option<String>,
    /// Look for a new version this often, at least 60. It is only reported.
    /// `0` never looks [default: 21600]
    #[arg(
        long,
        global = true,
        env = "GPROXY_UPDATE_CHECK_INTERVAL",
        value_name = "SECONDS"
    )]
    pub update_check_interval: Option<String>,
    /// Install what the check finds and restart
    #[arg(long, global = true, env = "GPROXY_UPDATE_AUTOMATIC", value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub update_automatic: Option<String>,
    /// Read this signed manifest, for example from a mirror
    #[arg(
        long,
        global = true,
        env = "GPROXY_UPDATE_MANIFEST_URL",
        value_name = "URL"
    )]
    pub update_manifest_url: Option<String>,
    /// `re-exec`, `supervisor` to exit with code 42, or `none`
    /// [default: re-exec]
    #[arg(
        long,
        global = true,
        env = "GPROXY_UPDATE_RESTART",
        value_name = "MODE"
    )]
    pub update_restart: Option<String>,
    #[command(flatten)]
    pub s3: S3,
    #[cfg(feature = "tls")]
    #[command(flatten)]
    pub tls: Tls,
}

#[cfg(feature = "tls")]
#[derive(Args)]
pub struct Tls {
    /// Serve HTTPS with a certificate of Let's Encrypt for these domains and
    /// public IP addresses, separated by commas. This accepts its terms of
    /// service
    #[arg(long, global = true, env = "GPROXY_TLS_NAMES", value_name = "NAMES")]
    pub tls_names: Option<String>,
    /// Use the certificate chain in this PEM file instead of requesting one
    #[arg(long, global = true, env = "GPROXY_TLS_CERT", value_name = "PATH")]
    pub tls_cert: Option<String>,
    /// The private key of --tls-cert
    #[arg(long, global = true, env = "GPROXY_TLS_KEY", value_name = "PATH")]
    pub tls_key: Option<String>,
    /// `http` proves control of the names on port 80, `tls` on port 443
    /// [default: http]
    #[arg(long, global = true, env = "GPROXY_TLS_CHALLENGE", value_name = "KIND")]
    pub tls_challenge: Option<String>,
    /// Port 80 of every name must lead to this one [default: 80]
    #[arg(long, global = true, env = "GPROXY_TLS_HTTP_PORT", value_name = "PORT")]
    pub tls_http_port: Option<String>,
    /// Prove control of domains with DNS records at Cloudflare instead
    #[arg(
        long,
        global = true,
        env = "GPROXY_TLS_CLOUDFLARE_TOKEN",
        value_name = "TOKEN",
        hide_env_values = true
    )]
    pub tls_cloudflare_token: Option<String>,
    /// The same for other DNS services. Called with `add` or `remove`, the name
    /// of a TXT record and its value
    #[arg(
        long,
        global = true,
        env = "GPROXY_TLS_DNS_COMMAND",
        value_name = "PATH"
    )]
    pub tls_dns_command: Option<String>,
    /// Seconds until new DNS records are visible [default: 30]
    #[arg(
        long,
        global = true,
        env = "GPROXY_TLS_DNS_WAIT",
        value_name = "SECONDS"
    )]
    pub tls_dns_wait: Option<String>,
    /// Test with certificates that no client trusts
    #[arg(long, global = true, env = "GPROXY_TLS_STAGING", value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub tls_staging: Option<String>,
}

#[derive(Args)]
pub struct S3 {
    /// Keep files, logged media and vocabularies in this bucket
    #[arg(long, global = true, env = "GPROXY_S3_BUCKET", value_name = "NAME")]
    pub s3_bucket: Option<String>,
    #[arg(long, global = true, env = "GPROXY_S3_ENDPOINT", value_name = "URL")]
    pub s3_endpoint: Option<String>,
    #[arg(long, global = true, env = "GPROXY_S3_REGION", value_name = "REGION")]
    pub s3_region: Option<String>,
    #[arg(long, global = true, env = "GPROXY_S3_PREFIX", value_name = "PATH")]
    pub s3_prefix: Option<String>,
    #[arg(
        long,
        global = true,
        env = "GPROXY_S3_ACCESS_KEY_ID",
        value_name = "ID",
        hide_env_values = true
    )]
    pub s3_access_key_id: Option<String>,
    #[arg(
        long,
        global = true,
        env = "GPROXY_S3_SECRET_ACCESS_KEY",
        value_name = "KEY",
        hide_env_values = true
    )]
    pub s3_secret_access_key: Option<String>,
}

pub fn text(value: Option<String>) -> Option<String> {
    let value = value?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

pub fn list(value: Option<String>) -> Option<Vec<String>> {
    let entries = text(value)?;
    let entries = entries.split(',').map(str::trim);
    Some(
        entries
            .filter(|entry| !entry.is_empty())
            .map(Into::into)
            .collect(),
    )
}

pub fn flag(value: Option<String>, name: &str) -> Result<Option<bool>> {
    let Some(value) = text(value) else {
        return Ok(None);
    };
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(Some(true)),
        "0" | "false" | "no" | "off" => Ok(Some(false)),
        _ => Err(format!("{name} must be true or false").into()),
    }
}

pub fn interval(value: Option<String>, default: u64, name: &str) -> Result<Option<Duration>> {
    let seconds = match text(value).as_deref() {
        None => default,
        Some("off" | "never") => 0,
        Some(value) => value
            .parse()
            .ok()
            .filter(|&seconds| seconds == 0 || seconds >= 60)
            .ok_or_else(|| format!("{name} must be 0 or at least 60 seconds"))?,
    };
    Ok((seconds > 0).then(|| Duration::from_secs(seconds)))
}

/// Variables from `.env`, or the file GPROXY_ENV_FILE names. Those that are
/// already set win.
pub fn load_env_file() -> Result<()> {
    let named = std::env::var("GPROXY_ENV_FILE")
        .ok()
        .filter(|v| !v.is_empty());
    let path = named.as_deref().unwrap_or(".env");
    match dotenvy::from_path(path) {
        Err(dotenvy::Error::Io(error))
            if named.is_none() && error.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(())
        }
        // Parser messages quote the line, which may hold a secret.
        Err(dotenvy::Error::LineParse(..)) => Err(format!("{path} is malformed").into()),
        result => result.map_err(|error| format!("cannot read {path}: {error}").into()),
    }
}

impl Options {
    /// The desktop app takes the variables. It has no such flags.
    pub fn from_env() -> Result<Self> {
        Ok(Cli::try_parse_from(["gproxy"])?.options)
    }
}
