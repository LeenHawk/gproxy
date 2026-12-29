//! Signed package selection shared by the CLI, the console and the desktop
//! process. The desktop only installs from its native menu.
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use futures_util::StreamExt;
use semver::{Prerelease, Version};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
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
    pub fn parse(name: &str) -> Result<Self> {
        match name.to_ascii_lowercase().as_str() {
            "release" | "releases" | "stable" => Ok(Self::Release),
            "beta" => Ok(Self::Beta),
            "dev" | "development" => Ok(Self::Dev),
            "alpha" => Ok(Self::Alpha),
            _ => Err("the update channel must be release, beta, dev or alpha".into()),
        }
    }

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

/// The layout of the data directory. Raise it when an older build cannot be
/// upgraded in place any more, along with `OLDEST_DATA` of the signer.
const DATA_VERSION: u32 = 5;

/// The format of gproxy 4, which updates to this version with it.
#[derive(Deserialize)]
struct Manifest {
    channel: Channel,
    /// The commit on the dev channel.
    version: String,
    #[serde(default)]
    notes_url: Option<String>,
    min_compatible_data_version: u32,
    artifacts: Vec<Artifact>,
    signature: String,
}

#[derive(Deserialize)]
struct Artifact {
    target_triple: String,
    url: String,
    sha256: String,
    size: u64,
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

impl Channel {
    fn name(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Beta => "beta",
            Self::Dev => "dev",
            Self::Alpha => "alpha",
        }
    }
}

/// A beta build comes before the next patch release.
fn current() -> Result<Version> {
    let mut version = Version::parse(env!("CARGO_PKG_VERSION"))?;
    if option_env!("GPROXY_BUILD_CHANNEL") == Some("beta") {
        let sequence = option_env!("GPROXY_BUILD_SEQUENCE").unwrap_or("0");
        version.patch += 1;
        version.pre = Prerelease::new(&format!("beta.{sequence}"))?;
    }
    Ok(version)
}

impl Manifest {
    /// The signature covers these lines and not the JSON.
    fn payload(&self) -> String {
        let notes = self.notes_url.as_deref().unwrap_or_default();
        let mut text = format!(
            "{}\n{}\n{notes}\n{}\n",
            self.channel.name(),
            self.version,
            self.min_compatible_data_version
        );
        for file in &self.artifacts {
            text += &format!(
                "{}|{}|{}|{}\n",
                file.target_triple, file.url, file.sha256, file.size
            );
        }
        text
    }

    /// Whether it offers a newer build.
    fn verify(&self, channel: Channel) -> Result<bool> {
        verify_bytes(self.payload().as_bytes(), &self.signature)?;
        if self.channel != channel {
            return Err("update belongs to a different channel".into());
        }
        let newer = match channel {
            Channel::Dev => Some(self.version.as_str()) != option_env!("GPROXY_BUILD_COMMIT"),
            _ => Version::parse(&self.version)? > current()?,
        };
        if newer && self.min_compatible_data_version > DATA_VERSION {
            return Err("this update cannot open the data of this version".into());
        }
        Ok(newer)
    }
}

pub struct Update {
    client: Client,
    manifest: Manifest,
}

/// `url` is the manifest of a mirror.
pub async fn check(channel: Channel, url: Option<&str>) -> Result<Option<Update>> {
    let client = Client::builder()
        .redirect(wreq::redirect::Policy::limited(10))
        .user_agent(concat!("gproxy/", env!("CARGO_PKG_VERSION")))
        .https_only(url.is_none())
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(300))
        .build()?;
    let url = match url {
        Some(url) => url.to_owned(),
        None => format!("{}/manifest.json", channel.base()),
    };
    let reply = client
        .get(url)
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
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    Ok(manifest
        .verify(channel)?
        .then_some(Update { client, manifest }))
}

impl Update {
    pub(crate) fn channel(&self) -> Channel {
        self.manifest.channel
    }

    pub fn version(&self) -> &str {
        &self.manifest.version
    }

    /// `edition` follows the target in the name of the package's entry.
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
        let target = format!("{}{edition}", env!("GPROXY_TARGET"));
        let mut files = self.manifest.artifacts.iter();
        let file = files
            .find(|file| file.target_triple == target)
            .ok_or_else(|| format!("no update package for {target}"))?;
        let response = self
            .client
            .get(&file.url)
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

/// `default` is the channel of the settings.
pub fn run(
    options: crate::args::Update,
    default: Option<String>,
    url: Option<String>,
) -> Result<()> {
    let channel = match options.channel.or(default) {
        Some(name) => Channel::parse(&name)?,
        None => Channel::default(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let Some(update) = check(channel, url.as_deref()).await? else {
                println!("No newer {channel:?} build.");
                return Ok(());
            };
            println!("Available: {}", update.version());
            if !options.check {
                let package = update.download(EDITION, ".zip").await?;
                install(
                    &std::env::current_exe()?.canonicalize()?,
                    &package,
                    "gproxy",
                )?;
                println!("Installed. Restart any running gateway to use the new build.");
            }
            Ok(())
        })
}

pub(crate) const EDITION: &str = if cfg!(feature = "console") {
    ""
} else {
    "-headless"
};

/// Replace the executable with the program `name` of a verified package. The
/// old one stays next to it for `rollback`.
pub fn install(executable: &Path, package: &Path, name: &str) -> Result<()> {
    let folder = executable.parent().ok_or("invalid executable path")?;
    let staged = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    extract(package, &staged, name)?;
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

fn extract(package: &Path, binary: &Path, name: &str) -> Result<()> {
    let file = fs::File::open(package)?;
    let mut out = fs::File::create(binary)?;
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut archive = zip::ZipArchive::new(file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let path = entry.enclosed_name();
        if entry.is_file() && path.is_some_and(|path| path.ends_with(&name)) {
            io::copy(&mut entry, &mut out)?;
            return Ok(());
        }
    }
    Err("the update package has no executable".into())
}
