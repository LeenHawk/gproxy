//! Signed package selection shared by the CLI and the desktop process.
//! Only local UI and CLI commands can initiate an installation.
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{ffi::OsString, fs, io, path::Path, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Release,
    Beta,
    Dev,
}

impl Default for Channel {
    fn default() -> Self {
        match option_env!("GPMUX_BUILD_CHANNEL") {
            Some("dev") => Self::Dev,
            Some("beta") => Self::Beta,
            _ => Self::Release,
        }
    }
}

impl Channel {
    fn base(self) -> String {
        let repo = option_env!("GPMUX_UPDATE_REPOSITORY").unwrap_or(env!("CARGO_PKG_REPOSITORY"));
        let release = match self {
            Self::Release => "latest/download",
            Self::Beta => "download/staging",
            Self::Dev => "download/nightly",
        };
        format!("{repo}/releases/{release}")
    }
}

// The signer in scripts/gpmux-package.py writes these fields in declaration
// order, with compact JSON separators. The signature itself is excluded.
#[derive(Serialize, Deserialize)]
struct Manifest {
    version: String,
    commit: String,
    channel: Channel,
    sequence: u64,
    files: Vec<Package>,
    #[serde(skip_serializing)]
    signature: String,
}

#[derive(Serialize, Deserialize)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
}

impl Manifest {
    fn verify(&self, channel: Channel, public_key: &str) -> Result<bool> {
        let key = STANDARD
            .decode(public_key.trim())?
            .try_into()
            .map_err(|_| "invalid update public key")?;
        let signature = Signature::from_slice(&STANDARD.decode(&self.signature)?)?;
        VerifyingKey::from_bytes(&key)?.verify_strict(&serde_json::to_vec(self)?, &signature)?;
        if self.channel != channel {
            return Err("update belongs to a different channel".into());
        }
        let available = Version::parse(&self.version)?;
        let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
        if available.major != current.major {
            return Err("a different major version requires manual migration".into());
        }
        if channel == Channel::Release && !available.pre.is_empty() {
            return Err("a stable release cannot be a prerelease".into());
        }
        // Rolling builds can share the workspace version. A signed run number
        // distinguishes them without repeatedly offering an older commit.
        let order = available.cmp_precedence(&current);
        Ok(order.is_gt()
            || (order.is_eq()
                && channel != Channel::Release
                && self.sequence > option_env!("GPMUX_BUILD_SEQUENCE").unwrap_or("0").parse()?
                && Some(self.commit.as_str()) != option_env!("GPMUX_BUILD_COMMIT")))
    }
}

pub struct Update {
    client: Client,
    channel: Channel,
    manifest: Manifest,
}

pub async fn check(channel: Channel) -> Result<Option<Update>> {
    let client = Client::builder()
        .user_agent(concat!("gpmux/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(300))
        .build()?;
    let mut reply = client
        .get(format!("{}/manifest.json", channel.base()))
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("update manifest exceeds 1 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    let key = option_env!("GPMUX_UPDATE_PUBKEY").unwrap_or(include_str!("../update-key.pub"));
    Ok(manifest.verify(channel, key)?.then_some(Update {
        client,
        channel,
        manifest,
    }))
}

impl Update {
    pub fn description(&self) -> String {
        format!(
            "{} ({})",
            self.manifest.version,
            self.manifest.commit.chars().take(12).collect::<String>()
        )
    }

    /// The package name comes from the installation, never from an HTTP header.
    pub async fn download(&self, edition: &str, suffix: &str) -> Result<tempfile::TempPath> {
        use tokio::io::AsyncWriteExt;
        let name = format!(
            "{edition}-{}-{}{suffix}",
            self.manifest.version,
            env!("GPMUX_TARGET")
        );
        let file = self
            .manifest
            .files
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| format!("no update package for {name}"))?;
        let mut response = self
            .client
            .get(format!("{}/{name}", self.channel.base()))
            .send()
            .await?
            .error_for_status()?;
        let (handle, path) = tempfile::Builder::new()
            .suffix(suffix)
            .tempfile()?
            .into_parts();
        let mut writer = tokio::fs::File::from_std(handle);
        let mut hash = Sha256::new();
        let mut remaining = file.size;
        while let Some(chunk) = response.chunk().await? {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or("oversized update")?;
            hash.update(&chunk);
            writer.write_all(&chunk).await?;
        }
        writer.flush().await?;
        if remaining != 0 || hex::encode(hash.finalize()) != file.sha256 {
            return Err("update size or SHA-256 mismatch".into());
        }
        Ok(path)
    }
}

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let mut channel = Channel::default();
    let mut check_only = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--check") => check_only = true,
            Some("--channel") => {
                channel = match args.next().as_deref().and_then(|s| s.to_str()) {
                    Some("release") => Channel::Release,
                    Some("beta") => Channel::Beta,
                    Some("dev") => Channel::Dev,
                    _ => return Err("--channel expects release, beta or dev".into()),
                }
            }
            _ => return Err("usage: gpmux update [--check] [--channel release|beta|dev]".into()),
        }
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let Some(update) = check(channel).await? else {
                println!("No newer {channel:?} build.");
                return Ok(());
            };
            println!("Available: {}", update.description());
            if !check_only {
                let edition = if cfg!(feature = "console") {
                    "gpmux"
                } else {
                    "gpmux-headless"
                };
                let suffix = if cfg!(windows) { ".zip" } else { ".tar.gz" };
                let package = update.download(edition, suffix).await?;
                let staging = tempfile::tempdir()?;
                let binary = staging
                    .path()
                    .join(if cfg!(windows) { "gpmux.exe" } else { "gpmux" });
                extract(&package, &binary)?;
                self_replace::self_replace(&binary)?;
                println!("Installed. Restart any running gateway to use the new build.");
            }
            Ok(())
        })
}

fn extract(package: &Path, binary: &Path) -> Result<()> {
    let file = fs::File::open(package)?;
    let mut out = fs::File::create(binary)?;
    #[cfg(unix)]
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(file)).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file() && entry.path()?.ends_with("gpmux") {
            io::copy(&mut entry, &mut out)?;
            return Ok(());
        }
    }
    #[cfg(windows)]
    {
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            if entry.is_file() && entry.name().ends_with("/gpmux.exe") {
                io::copy(&mut entry, &mut out)?;
                return Ok(());
            }
        }
    }
    Err("update archive has no gateway executable".into())
}
