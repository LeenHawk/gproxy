//! A console that an administrator uploaded, served instead of the built-in one.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::UNIX_EPOCH,
};
use tokio::{sync::Mutex, task::spawn_blocking};

const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 256 << 20;

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ConsoleBundle {
    pub installed_at_ms: i64,
    pub files: usize,
    pub bytes: u64,
}

/// Kept in `current` below its folder, next to a description.
pub struct CustomConsole {
    folder: PathBuf,
    installed: AtomicBool,
    changing: Mutex<()>,
}

impl CustomConsole {
    pub fn open(folder: PathBuf) -> Arc<Self> {
        let installed = folder.join("current/index.html").is_file();
        Arc::new(Self {
            folder,
            installed: installed.into(),
            changing: Mutex::default(),
        })
    }

    pub fn installed(&self) -> bool {
        self.installed.load(Ordering::Acquire)
    }

    pub async fn bundle(&self) -> Option<ConsoleBundle> {
        if !self.installed() {
            return None;
        }
        let text = tokio::fs::read(self.folder.join("bundle.json"))
            .await
            .ok()?;
        serde_json::from_slice(&text).ok()
    }

    pub(super) async fn read(&self, path: &str) -> Option<Vec<u8>> {
        let path = plain(path)?;
        tokio::fs::read(self.folder.join("current").join(path))
            .await
            .ok()
    }

    /// The archive replaces the current bundle only after it was unpacked.
    pub async fn install(&self, archive: Vec<u8>) -> Result<ConsoleBundle, String> {
        let _changing = self.changing.lock().await;
        let folder = self.folder.clone();
        let bundle = spawn_blocking(move || replace(&folder, &archive))
            .await
            .map_err(|error| error.to_string())??;
        self.installed.store(true, Ordering::Release);
        Ok(bundle)
    }

    pub async fn remove(&self) -> io::Result<()> {
        let _changing = self.changing.lock().await;
        self.installed.store(false, Ordering::Release);
        let folder = self.folder.clone();
        spawn_blocking(move || clear(&folder))
            .await
            .map_err(io::Error::other)?
    }
}

fn clear(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn replace(folder: &Path, archive: &[u8]) -> Result<ConsoleBundle, String> {
    let (next, current, old) = (
        folder.join("next"),
        folder.join("current"),
        folder.join("old"),
    );
    let failed = |error: io::Error| format!("the console cannot be stored: {error}");
    clear(&next).map_err(failed)?;
    let bundle = unpack(archive, &next).inspect_err(|_| {
        let _ = clear(&next);
    })?;
    let text = serde_json::to_vec(&bundle).map_err(|error| error.to_string())?;
    clear(&old).map_err(failed)?;
    if current.exists() {
        fs::rename(&current, &old).map_err(failed)?;
    }
    if let Err(error) = fs::rename(&next, &current) {
        let _ = fs::rename(&old, &current);
        return Err(failed(error));
    }
    fs::write(folder.join("bundle.json"), text).map_err(failed)?;
    clear(&old).map_err(failed)?;
    Ok(bundle)
}

/// A relative path that cannot leave its folder on any system.
fn plain(path: &str) -> Option<&str> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let safe = |part: &str| !matches!(part, "" | "." | "..") && !part.contains(['\\', ':', '\0']);
    path.split('/').all(safe).then_some(path)
}

fn unpack(archive: &[u8], target: &Path) -> Result<ConsoleBundle, String> {
    let broken = |error: zip::result::ZipError| format!("not a readable ZIP archive: {error}");
    let failed = |error: io::Error| format!("the archive cannot be unpacked: {error}");
    let mut zip = zip::ZipArchive::new(io::Cursor::new(archive)).map_err(broken)?;
    if zip.len() > MAX_FILES {
        return Err(format!("the archive has more than {MAX_FILES} files"));
    }
    let mut files = Vec::new();
    for index in 0..zip.len() {
        let file = zip.by_index_raw(index).map_err(broken)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().map_err(broken)?.into_owned();
        if file.is_symlink() {
            return Err(format!("the archive contains a symbolic link: {name}"));
        }
        let path = plain(&name).ok_or_else(|| format!("unsafe path in the archive: {name}"))?;
        // Added by macOS.
        if !path.starts_with("__MACOSX/") && !path.ends_with(".DS_Store") {
            files.push((index, path.to_owned()));
        }
    }
    // A build is often packed together with its folder.
    let within = |folder: &str| {
        let index = format!("{folder}index.html");
        files.iter().any(|(_, path)| *path == index)
            && files.iter().all(|(_, path)| path.starts_with(folder))
    };
    let folder = files
        .first()
        .and_then(|(_, path)| path.split_once('/'))
        .map(|(first, _)| format!("{first}/"));
    let root = ["".to_owned()].into_iter().chain(folder);
    let root = root
        .into_iter()
        .find(|folder| within(folder))
        .ok_or("the archive has no index.html at its top or in its only folder")?;

    let mut bytes = 0;
    for (index, path) in &files {
        let path = target.join(&path[root.len()..]);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        let mut out = fs::File::create(&path).map_err(failed)?;
        let file = zip.by_index(*index).map_err(broken)?;
        bytes += io::copy(&mut file.take(MAX_BYTES - bytes + 1), &mut out).map_err(failed)?;
        if bytes > MAX_BYTES {
            return Err(format!(
                "the archive unpacks to more than {} MiB",
                MAX_BYTES >> 20
            ));
        }
    }
    Ok(ConsoleBundle {
        installed_at_ms: UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64,
        files: files.len(),
        bytes,
    })
}

pub(super) fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
