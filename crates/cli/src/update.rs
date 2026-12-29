//! Signed package selection shared by the CLI, the console and the desktop
//! process. The desktop only installs from its native menu.
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use futures_util::StreamExt;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use wreq::{Client, StatusCode};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Release,
    Beta,
    Dev,
    Alpha,
}

impl Default for Channel {
    fn default() -> Self {
        match option_env!("GPROXY_BUILD_CHANNEL") {
            Some("dev") => Self::Dev,
            Some("beta") => Self::Beta,
            Some("alpha") => Self::Alpha,
            _ => Self::Release,
        }
    }
}

impl Channel {
    fn base(self) -> String {
        let repo = option_env!("GPROXY_UPDATE_REPOSITORY").unwrap_or(env!("CARGO_PKG_REPOSITORY"));
        let release = match self {
            Self::Release => "latest/download",
            Self::Beta => "download/staging",
            Self::Dev => "download/nightly",
            Self::Alpha => "download/alpha",
        };
        format!("{repo}/releases/{release}")
    }
}

// The signer in scripts/gproxy-package.py writes these fields in declaration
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

#[derive(Deserialize)]
struct Published {
    version: String,
}

#[derive(Serialize, Deserialize)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
}

/// The key that signs manifests and announcements.
pub(crate) fn public_key() -> &'static str {
    option_env!("GPROXY_UPDATE_PUBKEY").unwrap_or(include_str!("../update-key.pub"))
}

pub(crate) fn verify_bytes(bytes: &[u8], signature: &str) -> Result<()> {
    let key = STANDARD
        .decode(public_key().trim())?
        .try_into()
        .map_err(|_| "invalid update public key")?;
    let signature = Signature::from_slice(&STANDARD.decode(signature.trim())?)?;
    Ok(VerifyingKey::from_bytes(&key)?.verify_strict(bytes, &signature)?)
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
                && self.sequence
                    > option_env!("GPROXY_BUILD_SEQUENCE")
                        .unwrap_or("0")
                        .parse()?
                && Some(self.commit.as_str()) != option_env!("GPROXY_BUILD_COMMIT")))
    }
}

pub struct Update {
    client: Client,
    channel: Channel,
    manifest: Manifest,
}

pub async fn check(channel: Channel) -> Result<Option<Update>> {
    let client = Client::builder()
        .redirect(wreq::redirect::Policy::limited(10))
        .user_agent(concat!("gproxy/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(300))
        .build()?;
    let reply = client
        .get(format!("{}/manifest.json", channel.base()))
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if reply.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let reply = reply.error_for_status()?;
    let mut bytes = Vec::new();
    let mut stream = std::pin::pin!(reply.bytes_stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("update manifest exceeds 1 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    // An older major version signs a different format and is never an update.
    let published: Published = serde_json::from_slice(&bytes)?;
    if Version::parse(&published.version)?.major < Version::parse(env!("CARGO_PKG_VERSION"))?.major
    {
        return Ok(None);
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    Ok(manifest.verify(channel, public_key())?.then_some(Update {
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

    pub(crate) fn version(&self) -> &str {
        &self.manifest.version
    }

    pub(crate) fn commit(&self) -> &str {
        &self.manifest.commit
    }

    /// The package name comes from the installation, never from an HTTP header.
    pub async fn download(&self, edition: &str, suffix: &str) -> Result<tempfile::TempPath> {
        self.download_with(edition, suffix, |_, _| {}).await
    }

    /// Report the received and the total bytes after each part.
    pub(crate) async fn download_with(
        &self,
        edition: &str,
        suffix: &str,
        progress: impl Fn(u64, u64),
    ) -> Result<tempfile::TempPath> {
        use tokio::io::AsyncWriteExt;
        let name = format!(
            "{edition}-{}-{}{suffix}",
            self.manifest.version,
            env!("GPROXY_TARGET")
        );
        let file = self
            .manifest
            .files
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| format!("no update package for {name}"))?;
        let response = self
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
        let mut stream = std::pin::pin!(response.bytes_stream());
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or("oversized update")?;
            hash.update(&chunk);
            writer.write_all(&chunk).await?;
            progress(file.size - remaining, file.size);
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
                    Some("alpha") => Channel::Alpha,
                    _ => return Err("--channel expects release, beta, dev or alpha".into()),
                }
            }
            _ => {
                return Err(
                    "usage: gproxy update [--check] [--channel release|beta|dev|alpha]".into(),
                );
            }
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
                let package = update.download(EDITION, SUFFIX).await?;
                install(&std::env::current_exe()?.canonicalize()?, &package)?;
                println!("Installed. Restart any running gateway to use the new build.");
            }
            Ok(())
        })
}

pub(crate) const EDITION: &str = if cfg!(feature = "console") {
    "gproxy"
} else {
    "gproxy-headless"
};
pub(crate) const SUFFIX: &str = if cfg!(windows) { ".zip" } else { ".tar.gz" };

/// Replace the executable with the one in a verified package. The old one
/// stays next to it for `rollback`.
pub(crate) fn install(executable: &Path, package: &Path) -> Result<()> {
    let folder = executable.parent().ok_or("invalid executable path")?;
    let staged = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    extract(package, &staged)?;
    let kept = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    fs::copy(executable, &kept)?;
    kept.persist(previous(executable))?;
    replace(executable, staged)
}

pub(crate) fn previous(executable: &Path) -> PathBuf {
    let mut name = executable.as_os_str().to_owned();
    name.push(".prev");
    name.into()
}

/// Exchange the executable with the previous one, so this can be undone.
pub(crate) fn rollback(executable: &Path) -> Result<()> {
    let folder = executable.parent().ok_or("invalid executable path")?;
    let previous = previous(executable);
    let staged = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    fs::copy(&previous, &staged)?;
    let kept = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    fs::copy(executable, &kept)?;
    replace(executable, staged)?;
    kept.persist(previous)?;
    Ok(())
}

#[cfg(unix)]
fn replace(executable: &Path, staged: tempfile::TempPath) -> Result<()> {
    fs::set_permissions(&staged, fs::metadata(executable)?.permissions())?;
    fs::File::open(&staged)?.sync_all()?;
    staged.persist(executable)?;
    Ok(())
}

#[cfg(windows)]
fn replace(_: &Path, staged: tempfile::TempPath) -> Result<()> {
    Ok(self_replace::self_replace(&staged)?)
}

fn extract(package: &Path, binary: &Path) -> Result<()> {
    let file = fs::File::open(package)?;
    let mut out = fs::File::create(binary)?;
    #[cfg(unix)]
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(file)).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file() && entry.path()?.ends_with("gproxy") {
            io::copy(&mut entry, &mut out)?;
            return Ok(());
        }
    }
    #[cfg(windows)]
    {
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            if entry.is_file() && entry.name()?.ends_with("/gproxy.exe") {
                io::copy(&mut entry, &mut out)?;
                return Ok(());
            }
        }
    }
    Err("update archive has no gateway executable".into())
}
