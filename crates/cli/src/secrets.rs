//! Generated host secrets live in owner-only files. They are never printed.
use crate::Result;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Creates a new owner-only file and fails if it exists.
pub fn create(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn random_hex() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "system random source unavailable")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The variable wins over the file. A missing file is generated only if
/// `generate` allows it.
fn load(name: &str, path: &Path, generate: bool) -> Result<String> {
    match env::var(name) {
        Ok(value) if !value.is_empty() => return Ok(value),
        Ok(_) | Err(env::VarError::NotPresent) => {}
        Err(env::VarError::NotUnicode(_)) => {
            return Err(format!("{name} is not valid UTF-8").into());
        }
    }
    let failed = |e: io::Error| format!("{}: {e}", path.display());
    match fs::read_to_string(path) {
        Ok(value) => return Ok(value.trim().to_owned()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(e).into()),
        Err(_) if !generate => {
            return Err(format!(
                "the database is already initialized: restore {} or set {name}",
                path.display()
            )
            .into());
        }
        Err(_) => {}
    }
    let value = random_hex()?;
    let mut file = create(path).map_err(failed)?;
    writeln!(file, "{value}").map_err(failed)?;
    file.sync_all().map_err(failed)?;
    Ok(value)
}

const MASTER: &str = "GPROXY_MASTER_KEY";
const PREVIOUS: &str = "GPROXY_MASTER_KEY_PREVIOUS";

const NEXT: &str = "master.key.next";
const OLD: &str = "master.key.old";

type Key = [u8; 32];

/// The key in use, and the one that may still encrypt what is stored.
pub struct MasterKey {
    pub current: Key,
    pub previous: Option<Key>,
    /// The file that becomes `master.key` once nothing needs the old one.
    next: Option<PathBuf>,
}

pub fn hex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

/// A key of 64 hexadecimal digits, or 32 bytes in any base64 alphabet, as in v4.
pub fn parse(text: &str) -> Result<Key> {
    hex(text)
        .or_else(|| {
            [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
                .iter()
                .find_map(|alphabet| alphabet.decode(text).ok())?
                .try_into()
                .ok()
        })
        .ok_or_else(|| "the master key must be 32 bytes in hexadecimal or base64".into())
}

/// None if the file does not exist.
fn key_file(path: &Path) -> Result<Option<Key>> {
    match fs::read_to_string(path) {
        Ok(text) => parse(text.trim()).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display()).into()),
    }
}

/// Whether the environment and not a file sets the master key.
pub fn external() -> bool {
    env::var_os(MASTER).is_some_and(|value| !value.is_empty())
}

pub fn master_key(data_dir: &Path, generate: bool) -> Result<MasterKey> {
    let file = data_dir.join("master.key");
    if external() {
        let current = parse(load(MASTER, &file, false)?.trim())?;
        let previous = match env::var(PREVIOUS) {
            Ok(text) if !text.is_empty() => Some(parse(text.trim())?),
            _ => key_file(&file)?,
        };
        return Ok(MasterKey {
            current,
            previous: previous.filter(|key| *key != current),
            next: None,
        });
    }
    let next = data_dir.join(NEXT);
    if let Some(current) = key_file(&next)? {
        return Ok(MasterKey {
            current,
            // The last start may have stopped while it renamed the files.
            previous: match key_file(&file)? {
                None => key_file(&data_dir.join(OLD))?,
                key => key,
            },
            next: Some(next),
        });
    }
    Ok(MasterKey {
        current: parse(&load(MASTER, &file, generate)?)?,
        // Another process may have stored something after the change.
        previous: key_file(&data_dir.join(OLD))?,
        next: None,
    })
}

/// Generate the key that the next start changes to.
pub fn next_master_key(data_dir: &Path) -> io::Result<()> {
    let value = random_hex().map_err(io::Error::other)?;
    let draft = data_dir.join("master.key.draft");
    match fs::remove_file(&draft) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = create(&draft)?;
    writeln!(file, "{value}")?;
    file.sync_all()?;
    drop(file);
    fs::rename(draft, data_dir.join(NEXT))
}

impl MasterKey {
    /// Call when everything opens with the current key. The old one is kept
    /// for backups of the database.
    pub fn settle(&self, data_dir: &Path) -> io::Result<()> {
        let Some(next) = &self.next else {
            return Ok(());
        };
        let file = data_dir.join("master.key");
        match fs::rename(&file, data_dir.join(OLD)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => fs::rename(next, file),
        }
    }
}

pub fn admin_token(data_dir: &Path, generate: bool) -> Result<String> {
    let token = load(
        "GPROXY_ADMIN_TOKEN",
        &data_dir.join("admin.token"),
        generate,
    )?;
    if token.len() < 32 {
        return Err("the admin token must be at least 32 characters".into());
    }
    Ok(token)
}
