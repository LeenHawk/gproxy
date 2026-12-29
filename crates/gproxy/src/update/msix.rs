//! MSIX installs: the package is replaced, not the executable.
//!
//! An MSIX install lives under `WindowsApps`, which no user process may write,
//! so [`super::swap`] cannot work there. Instead the release's `.msix` is
//! handed to the Windows package manager, which registers it as an update of
//! the installed package.
//!
//! # What is trusted
//!
//! The signed manifest has no entry for the `.msix`: the release publishes an
//! unsigned package, and the Store-signed one replaces it a day or so later,
//! after the manifest was signed. So the manifest supplies the version and,
//! through the `.zip` URL its signature covers, the directory the package is
//! in. The package itself is authenticated by Windows, which refuses to
//! deploy one whose signature is not trusted. Before handing it over, this
//! module checks that it carries a signature at all, and that its identity is
//! this package's name and publisher at the manifest's version, so a package
//! for another product, another publisher or another version is refused here
//! rather than installed beside this one.
//!
//! The update is registered when every process of the package has exited, so
//! a running server keeps running the old version until it restarts.

use std::io::{Cursor, Read as _};

use super::config::UpdateError;

/// The largest package this module downloads. The manifest has no size for
/// it, so this bounds what a broken or hostile source can make it hold.
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

/// The largest `AppxManifest.xml` this module reads.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// A package identity, as `AppxManifest.xml` and the running package state it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub name: String,
    pub publisher: String,
    /// Four-part, e.g. `4.3.5.0`.
    pub version: String,
}

/// This process's package identity, or `None` when it is not running from an
/// MSIX install.
#[cfg(windows)]
pub(super) fn current() -> Option<Identity> {
    let id = windows::ApplicationModel::Package::Current()
        .ok()?
        .Id()
        .ok()?;
    let version = id.Version().ok()?;
    Some(Identity {
        name: id.Name().ok()?.to_string_lossy(),
        publisher: id.Publisher().ok()?.to_string_lossy(),
        version: format!(
            "{}.{}.{}.{}",
            version.Major, version.Minor, version.Build, version.Revision
        ),
    })
}

#[cfg(not(windows))]
pub(super) fn current() -> Option<Identity> {
    None
}

/// The package published beside the release archive the manifest names.
pub(super) fn package_url(archive_url: &str) -> Result<String, UpdateError> {
    archive_url
        .strip_suffix(".zip")
        .map(|base| format!("{base}.msix"))
        .ok_or_else(|| {
            UpdateError::Configuration(
                "this release's archive is not a .zip, so its MSIX package cannot be located"
                    .to_owned(),
            )
        })
}

/// The package version a release version is published as.
pub(super) fn package_version(release: &str) -> Result<String, UpdateError> {
    let release = release.trim().trim_start_matches('v');
    let parts: Vec<&str> = release.split('.').collect();
    if parts.len() == 3 && parts.iter().all(|part| part.parse::<u16>().is_ok()) {
        Ok(format!("{release}.0"))
    } else {
        Err(UpdateError::Configuration(format!(
            "`{release}` has no MSIX package; MSIX installs update only to stable releases"
        )))
    }
}

/// The processor architecture this build's package declares.
fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        other => other,
    }
}

/// Download the package, bounded by [`MAX_PACKAGE_BYTES`].
pub(super) async fn download(
    client: &wreq::Client,
    url: &str,
    progress: impl Fn(&str, u64) + Send + Sync,
) -> Result<Vec<u8>, UpdateError> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| UpdateError::Download(error.without_uri().to_string()))?;
    if !response.status().is_success() {
        return Err(UpdateError::Download(format!(
            "MSIX package returned HTTP {}",
            response.status().as_u16()
        )));
    }
    let mut bytes = Vec::new();
    use futures_util::TryStreamExt;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|error| UpdateError::Download(error.without_uri().to_string()))?
    {
        if (bytes.len() as u64).saturating_add(chunk.len() as u64) > MAX_PACKAGE_BYTES {
            return Err(UpdateError::Integrity);
        }
        bytes.extend_from_slice(&chunk);
        progress("downloading", bytes.len() as u64);
    }
    progress("verifying", bytes.len() as u64);
    Ok(bytes)
}

/// Refuse a package that is unsigned, or is not `installed` at `version`.
pub(super) fn verify(
    package: &[u8],
    installed: &Identity,
    version: &str,
) -> Result<(), UpdateError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(package)).map_err(|_| UpdateError::Archive)?;
    if zip.by_name("AppxSignature.p7x").is_err() {
        return Err(UpdateError::Configuration(
            "the MSIX package on this source is not signed yet; the Microsoft-signed package is \
             published within a few days of a release, so try again later"
                .to_owned(),
        ));
    }
    let mut text = String::new();
    zip.by_name("AppxManifest.xml")
        .map_err(|_| UpdateError::Archive)?
        .take(MAX_MANIFEST_BYTES)
        .read_to_string(&mut text)
        .map_err(|_| UpdateError::Archive)?;
    let attributes = identity_attributes(&text).ok_or(UpdateError::Archive)?;
    let attribute = |name: &str| {
        attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    if attribute("Name") != Some(installed.name.as_str())
        || attribute("Publisher") != Some(installed.publisher.as_str())
    {
        return Err(UpdateError::Configuration(
            "the downloaded MSIX package belongs to a different product or publisher than this \
             install"
                .to_owned(),
        ));
    }
    if attribute("Version") != Some(version) {
        return Err(UpdateError::Configuration(format!(
            "the downloaded MSIX package is version {}, not the {version} the manifest names",
            attribute("Version").unwrap_or("(none)")
        )));
    }
    if attribute("ProcessorArchitecture") != Some(architecture()) {
        return Err(UpdateError::Configuration(format!(
            "the downloaded MSIX package is for {}, not {}",
            attribute("ProcessorArchitecture").unwrap_or("(none)"),
            architecture()
        )));
    }
    Ok(())
}

/// The attributes of the `<Identity>` element. The manifest's root namespace
/// is the default one, so the element is unprefixed.
fn identity_attributes(xml: &str) -> Option<Vec<(String, String)>> {
    let start = xml
        .match_indices("<Identity")
        .find(|(index, tag)| {
            xml[index + tag.len()..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        })?
        .0
        + "<Identity".len();
    let end = start + xml[start..].find('>')?;
    let mut rest = xml[start..end].trim_end_matches('/');
    let mut attributes = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Some(attributes);
        }
        let equals = rest.find('=')?;
        let key = rest[..equals].trim().to_owned();
        rest = rest[equals + 1..].trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let close = rest[1..].find(quote)? + 1;
        attributes.push((key, unescape(&rest[1..close])));
        rest = &rest[close + 1..];
    }
}

fn unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Register `path` as an update of the installed package, deferred until
/// every process of the package has exited. Returns whether it is already
/// registered, which it is only when nothing of the package was running.
#[cfg(windows)]
pub(super) async fn deploy(path: std::path::PathBuf) -> Result<bool, UpdateError> {
    tokio::task::spawn_blocking(move || deploy_blocking(&path))
        .await
        .map_err(|error| UpdateError::Configuration(format!("MSIX deployment stopped: {error}")))?
}

#[cfg(windows)]
fn deploy_blocking(path: &std::path::Path) -> Result<bool, UpdateError> {
    use windows::{
        Foundation::Uri,
        Management::Deployment::{AddPackageOptions, PackageManager},
        core::HSTRING,
    };
    let failed = |error: windows::core::Error| {
        UpdateError::Configuration(format!("the MSIX package could not be installed: {error}"))
    };
    let url = url::Url::from_file_path(path).map_err(|()| {
        UpdateError::Configuration(format!("{} is not an absolute path", path.display()))
    })?;
    let uri = Uri::CreateUri(&HSTRING::from(url.as_str())).map_err(failed)?;
    let options = AddPackageOptions::new().map_err(failed)?;
    options
        .SetDeferRegistrationWhenPackagesAreInUse(true)
        .map_err(failed)?;
    let result = PackageManager::new()
        .map_err(failed)?
        .AddPackageByUriAsync(&uri, &options)
        .map_err(failed)?
        .join();
    match result {
        Ok(result) => Ok(result.IsRegistered().unwrap_or(false)),
        Err(error) => Err(failed(error)),
    }
}

#[cfg(not(windows))]
pub(super) async fn deploy(_path: std::path::PathBuf) -> Result<bool, UpdateError> {
    Err(UpdateError::Configuration(
        "MSIX packages can only be installed on Windows".to_owned(),
    ))
}
