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

#[cfg(not(target_os = "macos"))]
const PROGRAM: &str = "gproxy-desktop";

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
    // The names are those of gproxy 4, which updates to these packages too.
    let (edition, suffix) = match bundle_type() {
        #[cfg(target_os = "linux")]
        Some(BundleType::Deb) => ("-tauri-deb", ".deb"),
        #[cfg(target_os = "linux")]
        Some(BundleType::Rpm) => ("-tauri-rpm", ".rpm"),
        #[cfg(target_os = "linux")]
        Some(BundleType::AppImage) => ("-tauri-appimage", ".AppImage"),
        #[cfg(target_os = "macos")]
        Some(BundleType::App) => ("-tauri", ".zip"),
        #[cfg(windows)]
        Some(BundleType::Nsis) => ("-tauri-setup", ".exe"),
        #[cfg(target_env = "musl")]
        None if std::env::current_exe()? == std::path::Path::new("/usr/bin/gproxy-desktop") => {
            ("-tauri-apk", ".apk")
        }
        // The executable alone, as in the archives of gproxy 4.
        #[cfg(not(target_os = "macos"))]
        None => ("-tauri", ".zip"),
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
    let file = update.download(edition, suffix).await?;
    #[cfg(windows)]
    if suffix == ".exe" {
        use tauri::Manager;
        // Start NSIS only after the gateway has drained in-flight requests.
        app.manage(Installer(file.keep()?));
        app.exit(0);
        return Ok(());
    }
    async_runtime::spawn_blocking(move || replace(suffix, &file)).await??;
    app.request_restart();
    Ok(())
}

#[cfg(windows)]
fn replace(_: &str, file: &std::path::Path) -> cli::Result<()> {
    cli::update::install(&std::env::current_exe()?, file, PROGRAM)
}

#[cfg(target_os = "linux")]
fn replace(suffix: &str, file: &std::path::Path) -> cli::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};
    if suffix == ".zip" {
        return cli::update::install(&std::env::current_exe()?, file, PROGRAM);
    }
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
        // The signed manifest vouches for the file, not the keys of the system.
        ".apk" => command.args(["/sbin/apk", "add", "--allow-untrusted"]),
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
    zip::ZipArchive::new(fs::File::open(file)?)?.extract(stage.path())?;
    let new = stage.path().join("GPROXY.app");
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
