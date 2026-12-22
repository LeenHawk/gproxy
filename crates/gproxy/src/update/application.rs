//! Updating the desktop application, whose release is not one executable.
//!
//! The server is a single file and [`super::swap`] replaces it. The
//! application ships in a form per platform, and each form is replaced
//! differently:
//!
//! | Form | Where it comes from | How it is replaced |
//! |---|---|---|
//! | [`Form::Portable`] | the `.zip` unpacked anywhere writable (Linux, Windows) | the executable is swapped; on Windows the libraries beside it too |
//! | [`Form::Bundle`] | a macOS `.app` | the whole bundle is renamed aside and the new one renamed in |
//! | [`Form::SystemPackage`] | a `.deb` or Alpine `.apk` installed as root | the package manager, through `pkexec` |
//! | [`Form::Unsupported`] | a place this process cannot write | refused, with the reason |
//!
//! An MSIX install is none of these: [`super::msix`] handles it before this
//! module is asked.
//!
//! Every artifact named here has its own entry in the signed manifest, so its
//! size and hash are checked before anything is unpacked or handed to a
//! package manager.

use std::path::{Path, PathBuf};

use super::config::UpdateError;

/// The executable's file name inside every application archive: today's, and
/// the one the renamed project's releases carry.
#[cfg(not(windows))]
pub(super) const EXECUTABLE_NAMES: &[&str] = &["gproxy-desktop", "gpmux-desktop"];
#[cfg(windows)]
pub(super) const EXECUTABLE_NAMES: &[&str] = &["gproxy-desktop.exe", "gpmux-desktop.exe"];

/// A package manager that owns the installed files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Package {
    Deb,
    Apk,
}

impl Package {
    /// The suffix of this package's manifest entry.
    fn key(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::Apk => "apk",
        }
    }

    fn command(self, file: &Path) -> (&'static str, Vec<std::ffi::OsString>) {
        match self {
            Self::Deb => ("dpkg", vec!["-i".into(), file.into()]),
            // The file was verified against the signed manifest; the system's
            // key ring is not what vouches for it here.
            Self::Apk => (
                "apk",
                vec!["add".into(), "--allow-untrusted".into(), file.into()],
            ),
        }
    }
}

/// How this installation is replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Form {
    Portable,
    /// The bundle's root, `…/Name.app`.
    Bundle(PathBuf),
    SystemPackage(Package),
    Unsupported(String),
}

impl Form {
    /// Decide from where the running executable is.
    pub(super) fn of(executable: &Path) -> Self {
        let Some(directory) = executable.parent() else {
            return Self::Unsupported("the application's location has no directory".to_owned());
        };
        if cfg!(target_os = "macos")
            && let Some(bundle) = bundle_root(executable)
        {
            // Gatekeeper runs a quarantined application from a read-only
            // random path; nothing written there survives.
            if bundle.components().any(|part| {
                part.as_os_str()
                    .to_string_lossy()
                    .contains("AppTranslocation")
            }) {
                return Self::Unsupported(
                    "macOS is running this application from a temporary read-only location; \
                     move it to the Applications folder, open it from there and update again"
                        .to_owned(),
                );
            }
            return match bundle.parent() {
                Some(parent) if writable(parent) => Self::Bundle(bundle),
                _ => Self::Unsupported(format!(
                    "{} cannot be replaced by this user; install the new version from its disk \
                     image instead",
                    bundle.display()
                )),
            };
        }
        if writable(directory) {
            return Self::Portable;
        }
        if cfg!(target_os = "linux") {
            return Self::SystemPackage(if cfg!(target_env = "musl") {
                Package::Apk
            } else {
                Package::Deb
            });
        }
        Self::Unsupported(format!(
            "{} is not writable by this user, so the application cannot replace itself there",
            directory.display()
        ))
    }

    /// The manifest entry this form installs, for the application key `base`.
    pub(super) fn artifact_key(&self, base: &str) -> String {
        match self {
            Self::SystemPackage(package) => format!("{base}-{}", package.key()),
            _ => base.to_owned(),
        }
    }

    pub(super) fn rollback_available(&self, executable: &Path) -> bool {
        match self {
            Self::Portable => super::swap::rollback_available(executable),
            Self::Bundle(bundle) => previous_bundle(bundle).is_dir(),
            Self::SystemPackage(_) | Self::Unsupported(_) => false,
        }
    }
}

/// `…/Name.app` for an executable at `…/Name.app/Contents/MacOS/binary`.
fn bundle_root(executable: &Path) -> Option<PathBuf> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app")
        .then(|| bundle.to_owned())
}

/// Whether this process can create a file in `directory`. Asked by creating
/// one: permission bits do not describe ACLs, read-only mounts or sandboxes.
fn writable(directory: &Path) -> bool {
    let probe = directory.join(format!(".gproxy-update-probe-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Where the bundle an update replaced is kept. Hidden, beside the bundle, so
/// both renames stay on one filesystem.
fn previous_bundle(bundle: &Path) -> PathBuf {
    sibling(bundle, ".prev")
}

fn sibling(bundle: &Path, suffix: &str) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(bundle.file_name().unwrap_or_default());
    name.push(suffix);
    bundle.with_file_name(name)
}

/// Replace the portable installation's executable with the one in `archive`,
/// and on Windows the libraries published beside it.
pub(super) fn install_portable(
    archive: &[u8],
    executable: &Path,
    staging: &Path,
) -> Result<(), UpdateError> {
    let staged = super::extract::application(archive, staging, EXECUTABLE_NAMES)?;
    let result = (|| {
        for (name, library) in &staged.libraries {
            super::swap::install_sibling(&executable.with_file_name(name), library)?;
        }
        super::swap::install(executable, &staged.executable)
    })();
    let _ = std::fs::remove_file(&staged.executable);
    for (_, library) in &staged.libraries {
        let _ = std::fs::remove_file(library);
    }
    result
}

pub(super) fn rollback_portable(executable: &Path) -> Result<(), UpdateError> {
    super::swap::rollback(executable)?;
    // Libraries an update replaced, by the backups it left beside them.
    if let Some(directory) = executable.parent()
        && let Ok(entries) = std::fs::read_dir(directory)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.to_string_lossy();
            if let Some(library) = name.strip_suffix(".dll.prev") {
                super::swap::rollback_sibling(Path::new(&format!("{library}.dll")))?;
            }
        }
    }
    Ok(())
}

/// Replace the bundle at `bundle` with the one in `archive`.
///
/// Unpacked beside the bundle, so each rename is atomic. The bundle that was
/// running is kept for [`rollback_bundle`].
pub(super) fn install_bundle(archive: &[u8], bundle: &Path) -> Result<(), UpdateError> {
    let scratch = sibling(bundle, ".update");
    let _ = std::fs::remove_dir_all(&scratch);
    let result = super::extract::bundle(archive, &scratch).and_then(|unpacked| {
        let previous = previous_bundle(bundle);
        let _ = std::fs::remove_dir_all(&previous);
        exchange(bundle, &unpacked, &previous)
    });
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

pub(super) fn rollback_bundle(bundle: &Path) -> Result<(), UpdateError> {
    let previous = previous_bundle(bundle);
    if !previous.is_dir() {
        return Err(UpdateError::Rollback);
    }
    // Through a third name, so the bundle being left becomes the next
    // rollback target rather than being lost.
    let leaving = sibling(bundle, ".rollback-current");
    let _ = std::fs::remove_dir_all(&leaving);
    exchange(bundle, &previous, &leaving)?;
    std::fs::rename(&leaving, &previous)
        .map_err(|error| UpdateError::io(format!("renaming {}", leaving.display()), error))
}

/// Move `current` to `aside` and `replacement` to `current`, putting `current`
/// back if the second rename fails.
fn exchange(current: &Path, replacement: &Path, aside: &Path) -> Result<(), UpdateError> {
    std::fs::rename(current, aside)
        .map_err(|error| UpdateError::io(format!("moving {} aside", current.display()), error))?;
    std::fs::rename(replacement, current).map_err(|error| {
        let _ = std::fs::rename(aside, current);
        UpdateError::io(format!("replacing {}", current.display()), error)
    })
}

/// Hand a verified package file to the system's package manager as root.
///
/// `pkexec` asks the person at the screen, which is the only honest way for a
/// desktop application to become root. The file stays in the staging
/// directory when it cannot be installed, and the refusal names it.
pub(super) async fn install_package(package: Package, file: PathBuf) -> Result<(), UpdateError> {
    let (program, arguments) = package.command(&file);
    let by_hand = format!(
        "install it yourself: sudo {program} {}",
        arguments
            .iter()
            .map(|argument| argument.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new("pkexec")
            .arg(program)
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .status()
    })
    .await
    .map_err(|error| UpdateError::Configuration(format!("the installer stopped: {error}")))?;
    match status {
        Ok(status) if status.success() => {
            let _ = std::fs::remove_file(&file);
            Ok(())
        }
        // 126: the dialog was dismissed. 127: not authorized.
        Ok(status) if matches!(status.code(), Some(126 | 127)) => Err(UpdateError::Configuration(
            format!("administrator rights were not granted; to {by_hand}"),
        )),
        Ok(status) => Err(UpdateError::Configuration(format!(
            "the package manager refused the new version ({status}); to {by_hand}"
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(UpdateError::Configuration(format!(
                "this installation belongs to the system's package manager and `pkexec` is not \
                 available to ask for administrator rights; {by_hand}"
            )))
        }
        Err(error) => Err(UpdateError::io("starting pkexec", error)),
    }
}
