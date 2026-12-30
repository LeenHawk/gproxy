//! The first start takes over the data of the v4 application. Its files are
//! only read.
use cli::{Result, args::Options, config::Config, migrate};
use serde::Deserialize;
use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::async_runtime;
use tokio::net::TcpListener;

#[cfg(not(phone))]
pub const V4: &str = "com.leenhawk.gproxy.desktop";
/// Some releases of v4 had another name, and later ones still use its files.
#[cfg(not(phone))]
pub const IDS: [&str; 2] = [V4, "com.aetherhan.gpmux.desktop"];
const SETUP: &str = "desktop-setup.json";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Setup {
    data_dir: PathBuf,
}

#[derive(Deserialize)]
#[serde(default)]
struct Settings {
    host: String,
    port: u16,
    store: Database,
    file_storage: Files,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: Ipv4Addr::LOCALHOST.to_string(),
            port: 8787,
            store: Database::default(),
            file_storage: Files::default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Database {
    Sqlite { path: String },
    Url { dsn: String },
    Libsql,
}

impl Default for Database {
    fn default() -> Self {
        Self::Sqlite {
            path: "gproxy.db".into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Files {
    Fs { root: String },
    S3,
}

impl Default for Files {
    fn default() -> Self {
        Self::Fs {
            root: "files".into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Secrets {
    master_key: String,
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display()).into()),
    }
}

/// The messages of the parsers may quote a password.
fn invalid<E>(path: &Path) -> impl FnOnce(E) -> String {
    move |_| format!("{} is not valid", path.display())
}

/// `name`, or the file that a renamed release left in its place.
fn present(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let renamed = path.with_file_name(match name.ends_with(".toml") {
        true => "gpmux.toml",
        false => "gpmux.db",
    });
    let usual = matches!(name, "gproxy.toml" | "gproxy.db");
    match usual && !path.exists() && renamed.is_file() {
        true => renamed,
        false => path,
    }
}

fn data_dir(roots: impl IntoIterator<Item = PathBuf>) -> Result<Option<PathBuf>> {
    let root = roots.into_iter().find(|root| {
        [SETUP, "gproxy.db", "gpmux.db"]
            .iter()
            .any(|name| root.join(name).is_file())
    });
    let Some(root) = root else {
        return Ok(None);
    };
    let file = root.join(SETUP);
    match read(&file)? {
        Some(text) => {
            let setup: Setup = serde_json::from_str(&text).map_err(invalid(&file))?;
            Ok(Some(setup.data_dir))
        }
        None => Ok(Some(root)),
    }
}

fn master_key(data_dir: &Path) -> Result<Option<String>> {
    let file = data_dir.join("secrets.json");
    let placement = match read(&file)? {
        Some(text) => {
            let secrets: Secrets = serde_json::from_str(&text).map_err(invalid(&file))?;
            Some(secrets.master_key)
        }
        None => None,
    };
    if placement.as_deref() == Some("local") {
        return Ok(None);
    }
    // Phones have no store that v4 could use.
    #[cfg(phone)]
    return match placement {
        Some(_) => Err("its master key is not on this device".into()),
        None => Ok(None),
    };
    #[cfg(not(phone))]
    match keyring::Entry::new(V4, "master-key").and_then(|entry| entry.get_password()) {
        Ok(key) => Ok(Some(key)),
        Err(_) if placement.is_none() => Ok(None),
        Err(error) => Err(format!(
            "cannot read its master key, {V4} in the keychain of the system: {error}"
        )
        .into()),
    }
}

/// Both versions would refresh the same OAuth credentials.
async fn stopped(address: SocketAddr) -> Result<()> {
    for _ in 0..10 {
        if TcpListener::bind(address).await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(format!("it still runs on {address}, quit it first").into())
}

/// Whether one of `roots` had data to take over.
pub async fn run(roots: impl IntoIterator<Item = PathBuf>, dir: &Path) -> Result<bool> {
    let config = Config::desktop(Options::from_env()?, dir)?;
    if config.data_dir.exists() || config.dsn.is_some() {
        return Ok(false);
    }
    let Some(old) = data_dir(roots)? else {
        return Ok(false);
    };
    take_over(&old, dir, &config.data_dir)
        .await
        .map_err(|error| {
            format!(
                "Cannot take over the data of GPROXY 4 from {}: {error}\n\n\
                 To start without it, create the directory {}",
                old.display(),
                config.data_dir.display()
            )
        })?;
    Ok(true)
}

async fn take_over(old: &Path, dir: &Path, to: &Path) -> Result<()> {
    let file = present(old, "gproxy.toml");
    let settings: Settings = match read(&file)? {
        Some(text) => toml::from_str(&text).map_err(invalid(&file))?,
        None => Settings::default(),
    };
    let from = match settings.store {
        Database::Sqlite { path } => {
            let file = present(old, &path);
            if !file.is_file() {
                return Ok(());
            }
            file.to_str().ok_or("paths must be valid UTF-8")?.to_owned()
        }
        Database::Url { dsn } => dsn,
        Database::Libsql => return Err("libSQL databases cannot be taken over".into()),
    };
    let files = match settings.file_storage {
        Files::Fs { root } => Some(old.join(root)).filter(|files| files.is_dir()),
        Files::S3 => None,
    };
    let host: IpAddr = settings.host.parse().unwrap_or(Ipv4Addr::LOCALHOST.into());
    stopped((host, settings.port).into()).await?;
    tracing::info!(from = %old.display(), "taking over the data of gproxy 4");
    let secrets = old.to_owned();
    let key = async_runtime::spawn_blocking(move || master_key(&secrets)).await??;
    let file = dir.join("gproxy.toml");
    if !file.exists() && (host, settings.port) != (Ipv4Addr::LOCALHOST.into(), 8787) {
        fs::create_dir_all(dir)?;
        let port = settings.port;
        fs::write(file, format!("host = \"{host}\"\nport = {port}\n"))?;
    }
    migrate::desktop(from, files, key.as_deref(), to).await
}
