//! Starting at login for the current user. The entry the system reads is the
//! only record of it.
#[cfg(not(windows))]
use crate::takeover::V4;
#[cfg(not(windows))]
use std::fs;
use std::{io, path::PathBuf};
use tauri::{AppHandle, Manager};

/// Marks a start by the system, which keeps the window hidden.
pub const FLAG: &str = "--autostart";

fn executable(_app: &AppHandle) -> io::Result<PathBuf> {
    // An AppImage runs from a temporary mount.
    #[cfg(target_os = "linux")]
    if let Some(image) = _app.env().appimage {
        return Ok(image.into());
    }
    std::env::current_exe()
}

/// Built at startup, because an update replaces the running executable.
#[cfg(not(windows))]
pub struct Autostart {
    path: PathBuf,
    entry: String,
}

#[cfg(not(windows))]
impl Autostart {
    pub fn new(app: &AppHandle) -> tauri::Result<Self> {
        let id = &app.config().identifier;
        let entry = entry(id, &executable(app)?.display().to_string());
        #[cfg(target_os = "macos")]
        let path = app
            .path()
            .home_dir()?
            .join(format!("Library/LaunchAgents/{id}.plist"));
        #[cfg(not(target_os = "macos"))]
        let path = app
            .path()
            .config_dir()?
            .join(format!("autostart/{id}.desktop"));
        Ok(Self { path, entry })
    }

    pub fn enabled(&self) -> bool {
        fs::read_to_string(&self.path).is_ok_and(|text| text == self.entry)
    }

    pub fn set(&self, enabled: bool) -> io::Result<()> {
        if enabled {
            if let Some(directory) = self.path.parent() {
                fs::create_dir_all(directory)?;
            }
            return fs::write(&self.path, &self.entry);
        }
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The entry of v4 would start this program next to its own entry.
    pub fn take_over(&self) -> io::Result<()> {
        let extension = self.path.extension().unwrap_or_default();
        let name = format!("{V4}.{}", extension.display());
        let path = self.path.with_file_name(name);
        let entry = match fs::read_to_string(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            entry => entry?,
        };
        let off = ["Hidden=true", "X-GNOME-Autostart-enabled=false"];
        if !entry.lines().any(|line| off.contains(&line.trim())) {
            self.set(true)?;
        }
        fs::remove_file(path)
    }
}

#[cfg(target_os = "macos")]
fn entry(id: &str, executable: &str) -> String {
    let executable = executable.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{id}</string>
<key>ProgramArguments</key><array><string>{executable}</string><string>{FLAG}</string></array>
<key>ProcessType</key><string>Interactive</string>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    )
}

#[cfg(not(any(windows, target_os = "macos")))]
fn entry(_: &str, executable: &str) -> String {
    // The last step escapes the entry's string around the quoted argument.
    let argument = executable
        .replace('\\', r"\\")
        .replace('"', "\\\"")
        .replace('`', r"\`")
        .replace('$', r"\$")
        .replace('%', "%%")
        .replace('\\', r"\\");
    format!(
        "[Desktop Entry]\nType=Application\nName=GPROXY\nExec=\"{argument}\" {FLAG}\nTerminal=false\n"
    )
}

#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Task Manager records here which entries the user turned off.
#[cfg(windows)]
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

#[cfg(windows)]
pub struct Autostart {
    name: String,
    command: String,
}

#[cfg(windows)]
impl Autostart {
    pub fn new(app: &AppHandle) -> tauri::Result<Self> {
        Ok(Self {
            name: app.package_info().name.clone(),
            command: format!("\"{}\" {FLAG}", executable(app)?.display()),
        })
    }

    pub fn enabled(&self) -> bool {
        let user = windows_registry::CURRENT_USER;
        let registered = user.open(RUN).and_then(|key| key.get_string(&self.name));
        let state = user
            .open(APPROVED)
            .and_then(|key| key.get_bytes(&self.name));
        registered.is_ok_and(|command| command == self.command)
            && !state.is_ok_and(|state| state.first().is_some_and(|flag| flag & 1 == 1))
    }

    pub fn set(&self, enabled: bool) -> io::Result<()> {
        let user = windows_registry::CURRENT_USER;
        let change = || {
            let run = user.create(RUN)?;
            if enabled {
                // This choice is newer than the one in Task Manager.
                if let Ok(approved) = user.create(APPROVED) {
                    let _ = approved.remove_value(&self.name);
                }
                run.set_string(&self.name, &self.command)
            } else if run.get_string(&self.name).is_ok() {
                run.remove_value(&self.name)
            } else {
                Ok(())
            }
        };
        change().map_err(|error| io::Error::other(error.to_string()))
    }

    /// The entry of v4 would start this program next to its own entry.
    pub fn take_over(&self) -> io::Result<()> {
        let name = "GPROXY Desktop";
        let run = windows_registry::CURRENT_USER.open(RUN);
        let Ok(command) = run.and_then(|key| key.get_string(name)) else {
            return Ok(());
        };
        let v4 = Self {
            name: name.into(),
            command,
        };
        if v4.enabled() {
            self.set(true)?;
        }
        v4.set(false)
    }
}
