//! Unpacking the verified archive.
//!
//! # Only after the hash
//!
//! This module is called with bytes [`super::download::verify`] already
//! accepted, which is what makes reading a zip out of them safe to do at all:
//! a zip parser is a parser, and one fed arbitrary bytes from the network is
//! an attack surface. Here the bytes are exactly the ones the signed manifest
//! named the hash of.
//!
//! # What is extracted, and what is not
//!
//! One entry: the executable. Named `gproxy` or `gproxy.exe`, matched on the
//! **file name** of [`zip::read::ZipFile::enclosed_name`] — which is
//! `zip`'s own path-traversal check, so an entry called
//! `../../.ssh/authorized_keys` resolves to nothing and is skipped rather than
//! written. Nothing else in the archive is unpacked at all, so a release that
//! ships a README next to the binary does not put one anywhere.
//!
//! The staging directory is `0700` before anything lands in it. The staged
//! file is a future executable of a process that holds upstream credentials,
//! and a world-writable `/var/lib/gproxy/.update` would let anyone who can
//! write there choose what the next restart runs.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use super::config::UpdateError;

/// The names an artifact's executable can have. Windows first only in the
/// `.exe` sense — the search is by exact file name, so the order only decides
/// which wins in an archive that somehow carries both.
///
/// The `gpmux` names are what the project's releases carry once it is renamed.
/// The executable is written over the running one wherever that is, so the
/// name inside the archive never reaches the installation.
// Android ZIPs carry a shell launcher named `gproxy`; replace the ELF it runs.
#[cfg(target_os = "android")]
const EXECUTABLE_NAMES: &[&str] = &["gproxy.bin", "gproxy", "gpmux.bin", "gpmux"];
#[cfg(not(target_os = "android"))]
const EXECUTABLE_NAMES: &[&str] = &["gproxy", "gproxy.exe", "gpmux", "gpmux.exe"];

/// Unpack the executable into `directory`, returning the staged path.
pub(super) fn binary(archive: &[u8], directory: &Path) -> Result<PathBuf, UpdateError> {
    std::fs::create_dir_all(directory)
        .map_err(|error| UpdateError::io(format!("creating {}", directory.display()), error))?;
    restrict(directory)?;
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(|_| UpdateError::Archive)?;
    let index = EXECUTABLE_NAMES
        .iter()
        .find_map(|name| find(&mut zip, name))
        .ok_or(UpdateError::Archive)?;
    let mut entry = zip.by_index(index).map_err(|_| UpdateError::Archive)?;
    let path = directory.join("gproxy.staged");
    let mut output = std::fs::File::create(&path)
        .map_err(|error| UpdateError::io(format!("creating {}", path.display()), error))?;
    std::io::copy(&mut entry, &mut output)
        .map_err(|error| UpdateError::io(format!("writing {}", path.display()), error))?;
    Ok(path)
}

fn find(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, expected: &str) -> Option<usize> {
    (0..zip.len()).find(|index| {
        zip.by_index(*index)
            .ok()
            // `enclosed_name` is the traversal check: it returns `None` for an
            // absolute path, for anything with a `..` component, and for a
            // Windows drive prefix. An entry it refuses is an entry this
            // search never sees.
            .and_then(|entry| {
                entry
                    .enclosed_name()
                    .and_then(|path| path.file_name().map(ToOwned::to_owned))
            })
            .is_some_and(|name| name == expected)
    })
}

/// The application's executable and, on Windows, the libraries beside it.
pub(super) struct Staged {
    pub executable: PathBuf,
    /// File name in the installation, and where it was staged.
    pub libraries: Vec<(String, PathBuf)>,
}

/// Unpack the application's executable, named one of `names`, into
/// `directory`. On Windows the `.dll` files in the same archive directory come
/// with it: the executable was linked against exactly those.
pub(super) fn application(
    archive: &[u8],
    directory: &Path,
    names: &[&str],
) -> Result<Staged, UpdateError> {
    std::fs::create_dir_all(directory)
        .map_err(|error| UpdateError::io(format!("creating {}", directory.display()), error))?;
    restrict(directory)?;
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(|_| UpdateError::Archive)?;
    let index = names
        .iter()
        .find_map(|name| find(&mut zip, name))
        .ok_or(UpdateError::Archive)?;
    let home = zip
        .by_index(index)
        .ok()
        .and_then(|entry| entry.enclosed_name())
        .and_then(|path| path.parent().map(ToOwned::to_owned))
        .ok_or(UpdateError::Archive)?;
    let executable = directory.join("gproxy.staged");
    write_entry(&mut zip, index, &executable)?;
    let mut libraries = Vec::new();
    if cfg!(windows) {
        for index in 0..zip.len() {
            let Some(path) = zip
                .by_index(index)
                .ok()
                .filter(|entry| entry.is_file())
                .and_then(|entry| entry.enclosed_name())
            else {
                continue;
            };
            let is_library = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"));
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if is_library && path.parent() == Some(home.as_path()) {
                let staged = directory.join(format!("{name}.staged"));
                write_entry(&mut zip, index, &staged)?;
                libraries.push((name.to_owned(), staged));
            }
        }
    }
    Ok(Staged {
        executable,
        libraries,
    })
}

fn write_entry(
    zip: &mut zip::ZipArchive<Cursor<&[u8]>>,
    index: usize,
    path: &Path,
) -> Result<(), UpdateError> {
    let mut entry = zip.by_index(index).map_err(|_| UpdateError::Archive)?;
    let mut output = std::fs::File::create(path)
        .map_err(|error| UpdateError::io(format!("creating {}", path.display()), error))?;
    std::io::copy(&mut entry, &mut output)
        .map(|_| ())
        .map_err(|error| UpdateError::io(format!("writing {}", path.display()), error))
}

/// Unpack the one `Name.app` an archive holds into `scratch`, with its
/// permissions and symbolic links, and return where it is.
///
/// Anything outside that bundle is ignored. An entry that would leave it, or
/// a link to an absolute path, makes the whole archive invalid.
#[cfg(unix)]
pub(super) fn bundle(archive: &[u8], scratch: &Path) -> Result<PathBuf, UpdateError> {
    use std::io::Read as _;
    use std::os::unix::fs::PermissionsExt as _;

    let io = |path: &Path, error| UpdateError::io(format!("writing {}", path.display()), error);
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(|_| UpdateError::Archive)?;
    let mut root: Option<PathBuf> = None;
    std::fs::create_dir_all(scratch).map_err(|error| io(scratch, error))?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|_| UpdateError::Archive)?;
        let path = entry.enclosed_name().ok_or(UpdateError::Archive)?;
        let Some(top) = path
            .components()
            .next()
            .map(|part| PathBuf::from(part.as_os_str()))
        else {
            continue;
        };
        if top.extension().is_none_or(|extension| extension != "app") {
            continue;
        }
        match &root {
            Some(root) if *root != top => return Err(UpdateError::Archive),
            Some(_) => {}
            None => root = Some(top),
        }
        let target = scratch.join(&path);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|error| io(&target, error))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io(parent, error))?;
        }
        if entry.is_symlink() {
            let mut link = String::new();
            entry
                .read_to_string(&mut link)
                .map_err(|_| UpdateError::Archive)?;
            if Path::new(&link).is_absolute() {
                return Err(UpdateError::Archive);
            }
            std::os::unix::fs::symlink(&link, &target).map_err(|error| io(&target, error))?;
            continue;
        }
        let mode = entry.unix_mode().unwrap_or(0o644) & 0o777;
        let mut output = std::fs::File::create(&target).map_err(|error| io(&target, error))?;
        std::io::copy(&mut entry, &mut output).map_err(|error| io(&target, error))?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))
            .map_err(|error| io(&target, error))?;
    }
    let root = scratch.join(root.ok_or(UpdateError::Archive)?);
    if root.join("Contents").is_dir() {
        Ok(root)
    } else {
        Err(UpdateError::Archive)
    }
}

#[cfg(not(unix))]
pub(super) fn bundle(_archive: &[u8], _scratch: &Path) -> Result<PathBuf, UpdateError> {
    Err(UpdateError::Archive)
}

#[cfg(unix)]
fn restrict(path: &Path) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| UpdateError::io(format!("restricting {}", path.display()), error))
}

#[cfg(not(unix))]
fn restrict(_path: &Path) -> Result<(), UpdateError> {
    // Windows inherits the parent directory's ACL, and the data directory is
    // where the database already lives: a location an operator has already had
    // to get right.
    Ok(())
}

#[cfg(test)]
pub(super) mod fixture {
    //! A one-entry zip, which is what a release archive is.
    use std::io::Write as _;

    /// An archive holding `name` with `contents`, plus whatever extra entries
    /// the caller names first — for asserting that the search picks the
    /// executable and not the README.
    pub(crate) fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, contents) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_executable_is_extracted_and_nothing_else_is() {
        let directory = tempfile::tempdir().unwrap();
        let staging = directory.path().join(".update");
        let archive = fixture::archive(&[
            ("README.md", b"not an executable"),
            ("gproxy", b"the new binary"),
        ]);

        let staged = binary(&archive, &staging).unwrap();
        assert_eq!(std::fs::read(&staged).unwrap(), b"the new binary");
        // One file in the staging directory: the binary. The README went
        // nowhere.
        let written: Vec<_> = std::fs::read_dir(&staging)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(written, vec![std::ffi::OsString::from("gproxy.staged")]);
    }

    #[test]
    fn a_nested_path_is_still_found_by_its_file_name() {
        let directory = tempfile::tempdir().unwrap();
        let archive = fixture::archive(&[("gproxy-4.1.0-linux/gproxy", b"nested")]);
        let staged = binary(&archive, &directory.path().join(".update")).unwrap();
        assert_eq!(std::fs::read(staged).unwrap(), b"nested");
    }

    /// An entry that resolves outside the destination is skipped, so the
    /// archive cannot choose where it lands. `zip`'s `enclosed_name` is what
    /// refuses it; this test is here so a future change of that call is caught.
    #[test]
    fn a_traversing_entry_is_not_an_executable() {
        let directory = tempfile::tempdir().unwrap();
        let archive = fixture::archive(&[("../../gproxy", b"escaped")]);
        let error = binary(&archive, &directory.path().join(".update")).unwrap_err();
        assert!(matches!(error, UpdateError::Archive), "{error}");
    }

    #[test]
    fn an_archive_with_no_executable_in_it_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        for archive in [
            fixture::archive(&[("notes.txt", b"nothing to run")]),
            b"this is not a zip file at all".to_vec(),
            Vec::new(),
        ] {
            let error = binary(&archive, &directory.path().join(".update")).unwrap_err();
            assert!(matches!(error, UpdateError::Archive), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_staging_directory_is_not_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir().unwrap();
        let staging = directory.path().join(".update");
        binary(&fixture::archive(&[("gproxy", b"x")]), &staging).unwrap();
        let mode = std::fs::metadata(&staging).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{mode:o}");
    }
}
