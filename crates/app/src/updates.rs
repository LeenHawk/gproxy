//! Only the native menu can start an update. No installation command is exposed
//! to a webview or to clients of the gateway.
use crate::text;
pub(crate) use cli::update::Channel;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    AppHandle, async_runtime,
    utils::{config::BundleType, platform::bundle_type},
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub(crate) fn check(app: &AppHandle, channel: Channel) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::Relaxed) {
        return;
    }
    let app = app.clone();
    async_runtime::spawn(async move {
        if let Err(error) = install(&app, channel).await {
            app.dialog()
                .message(error.to_string())
                .title(text::system().update_failed)
                .kind(MessageDialogKind::Error)
                .show(|_| {});
        }
        RUNNING.store(false, Ordering::Relaxed);
    });
}

async fn install(app: &AppHandle, channel: Channel) -> cli::Result<()> {
    let Some(update) = cli::update::check(channel, None).await? else {
        app.dialog()
            .message(text::system().up_to_date)
            .title("GPROXY")
            .show(|_| {});
        return Ok(());
    };
    let suffix = match bundle_type() {
        #[cfg(target_os = "linux")]
        Some(BundleType::Deb) => ".deb",
        #[cfg(target_os = "linux")]
        Some(BundleType::Rpm) => ".rpm",
        #[cfg(target_os = "linux")]
        Some(BundleType::AppImage) => ".AppImage",
        #[cfg(target_os = "macos")]
        Some(BundleType::App) => ".app.tar.gz",
        #[cfg(windows)]
        Some(BundleType::Nsis) => "-setup.exe",
        _ => return Err(text::system().unpackaged.into()),
    };
    let question = format!(
        "GPROXY {} · {channel:?}\n\n{}",
        update.version(),
        text::system().confirm_update
    );
    let dialog = app
        .dialog()
        .message(question)
        .title("GPROXY")
        .buttons(MessageDialogButtons::OkCancel);
    if !async_runtime::spawn_blocking(move || dialog.blocking_show()).await? {
        return Ok(());
    }
    let file = update
        .download(&format!("-desktop{suffix}"), suffix)
        .await?;
    #[cfg(windows)]
    {
        use tauri::Manager;
        // Start NSIS only after the gateway has drained in-flight requests.
        app.manage(Installer(file.keep()?));
        app.exit(0);
    }
    #[cfg(unix)]
    {
        async_runtime::spawn_blocking(move || replace(suffix, &file)).await??;
        app.request_restart();
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn replace(suffix: &str, file: &std::path::Path) -> cli::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};
    if suffix == ".AppImage" {
        // The running executable is inside a read-only image. Replace the
        // outer file by renaming a staged copy on the same filesystem.
        let image = PathBuf::from(std::env::var_os("APPIMAGE").ok_or("missing AppImage path")?);
        let staged =
            tempfile::NamedTempFile::new_in(image.parent().ok_or("invalid AppImage path")?)?;
        fs::copy(file, staged.path())?;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
        staged.as_file().sync_all()?;
        staged.persist(image)?;
        return Ok(());
    }
    let mut command = Command::new("pkexec");
    match suffix {
        ".deb" => command.args(["/usr/bin/dpkg", "-i"]),
        ".rpm" => command.args(["/usr/bin/rpm", "-U", "--oldpackage", "--replacepkgs"]),
        _ => return Err("unsupported package format".into()),
    };
    if !command.arg(file).status()?.success() {
        return Err("The system package manager cancelled or rejected the update.".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn replace(_: &str, file: &std::path::Path) -> cli::Result<()> {
    use std::fs;
    let exe = std::env::current_exe()?;
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
        .ok_or("Run GPROXY from its installed .app bundle.")?;
    let stage = tempfile::tempdir_in(app.parent().ok_or("missing Applications directory")?)?;
    let archive = flate2::read::GzDecoder::new(fs::File::open(file)?);
    tar::Archive::new(archive).unpack(stage.path())?;
    let new = stage.path().join("gproxy.app");
    if !new.join(exe.strip_prefix(app)?).is_file() {
        return Err("The application bundle is missing its executable.".into());
    }
    let previous = stage.path().join("previous.app");
    fs::rename(app, &previous)?;
    if let Err(error) = fs::rename(new, app) {
        if fs::rename(&previous, app).is_err() {
            return Err(format!(
                "Restore the previous application from {}",
                stage.keep().display()
            )
            .into());
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(windows)]
struct Installer(std::path::PathBuf);

#[cfg(windows)]
pub fn after_shutdown(app: &AppHandle) {
    use tauri::Manager;
    if let Some(installer) = app.try_state::<Installer>()
        && let Err(error) = std::process::Command::new(&installer.0)
            .args(["/UPDATE", "/P", "/R"])
            .spawn()
    {
        tracing::error!(%error, path = %installer.0.display(), "cannot start the verified installer");
    }
}
