//! Generated host secrets live in owner-only files. They are never printed.
use crate::Result;
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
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

pub fn master_key(data_dir: &Path, generate: bool) -> Result<[u8; 32]> {
    let text = load("GPMUX_MASTER_KEY", &data_dir.join("master.key"), generate)?;
    let invalid = "the master key must be 64 hexadecimal characters";
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid.into());
    }
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| invalid)?;
    }
    Ok(key)
}

pub fn admin_token(data_dir: &Path, generate: bool) -> Result<String> {
    let token = load("GPMUX_ADMIN_TOKEN", &data_dir.join("admin.token"), generate)?;
    if token.len() < 32 {
        return Err("the admin token must be at least 32 characters".into());
    }
    Ok(token)
}
