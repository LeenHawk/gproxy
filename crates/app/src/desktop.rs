//! The tray icon, the window in the background and the settings in the menu.
use crate::{
    WINDOW,
    autostart::{self, Autostart},
    text,
    updates::{self, Channel},
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    net::SocketAddr,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{
    AppHandle, Manager, Window, WindowEvent, Wry, async_runtime,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

const TRAY: &str = "gproxy";

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    run_in_background: bool,
    channel: Channel,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            run_in_background: true,
            channel: Channel::default(),
        }
    }
}

struct Desktop {
    path: PathBuf,
    preferences: Mutex<Preferences>,
    autostart: Autostart,
    hidden: AtomicBool,
    menu: Submenu<Wry>,
    status: MenuItem<Wry>,
    login: CheckMenuItem<Wry>,
    background: CheckMenuItem<Wry>,
    channels: [(Channel, CheckMenuItem<Wry>); 4],
}

impl Desktop {
    fn preferences(&self) -> Preferences {
        *self
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, preferences: Preferences) -> io::Result<()> {
        if let Some(directory) = self.path.parent() {
            fs::create_dir_all(directory)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(&preferences)?)?;
        fs::rename(&temporary, &self.path)?;
        *self
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = preferences;
        Ok(())
    }

    /// The menu toggles an item before it reports the click.
    fn apply(&self, id: &str) -> io::Result<()> {
        let mut preferences = self.preferences();
        if *self.login.id() == id {
            let enabled = self.login.is_checked().map_err(io::Error::other)?;
            return self.autostart.set(enabled);
        } else if *self.background.id() == id {
            preferences.run_in_background =
                self.background.is_checked().map_err(io::Error::other)?;
        } else if let Some((channel, _)) = self.channels.iter().find(|(_, item)| *item.id() == id) {
            preferences.channel = *channel;
        } else {
            return Ok(());
        }
        self.save(preferences)
    }

    /// Shows what is in effect, also after a change that failed.
    fn refresh(&self) {
        let preferences = self.preferences();
        let _ = self.login.set_checked(self.autostart.enabled());
        let _ = self.background.set_checked(preferences.run_in_background);
        for (channel, item) in &self.channels {
            let _ = item.set_checked(*channel == preferences.channel);
        }
    }
}

fn load(path: &Path) -> Preferences {
    let read = fs::read(path).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?));
    read.unwrap_or_else(|error| {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::warn!(%error, path = %path.display(), "cannot read the desktop settings");
        }
        Preferences::default()
    })
}

/// Runs on the main thread, where macOS requires the tray icon to be created.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let text = text::system();
    let action =
        |id: &'static str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let option = |id: &'static str, label: &str| {
        CheckMenuItem::with_id(app, id, label, true, false, None::<&str>)
    };
    let name = format!("GPROXY {}", app.package_info().version);
    let status = MenuItem::with_id(app, "status", name, false, None::<&str>)?;
    let login = option("login", text.login)?;
    let background = option("background", text.background)?;
    let channels = [
        (Channel::Release, option("release", text.channels[0])?),
        (Channel::Beta, option("beta", text.channels[1])?),
        (Channel::Dev, option("dev", text.channels[2])?),
        (Channel::Alpha, option("alpha", text.channels[3])?),
    ];
    let channel = Submenu::with_items(
        app,
        text.channel,
        true,
        &[
            &channels[0].1,
            &channels[1].1,
            &channels[2].1,
            &channels[3].1,
        ],
    )?;
    let menu = Submenu::with_items(
        app,
        "GPROXY",
        true,
        &[
            &status,
            &action("open", text.open)?,
            &PredefinedMenuItem::separator(app)?,
            &login,
            &background,
            &channel,
            &action("check", text.check)?,
            &PredefinedMenuItem::separator(app)?,
            &action("quit", text.quit)?,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .menu(&menu)
        .tooltip("GPROXY")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    // The Linux backend panics when the indicator library is not installed.
    match catch_unwind(AssertUnwindSafe(|| tray.build(app))) {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => tracing::warn!(%error, "cannot create the tray icon"),
        Err(_) => tracing::warn!("cannot load the tray library"),
    }
    let path = app.path().app_config_dir()?.join("desktop.json");
    let desktop = Desktop {
        preferences: Mutex::new(load(&path)),
        path,
        autostart: Autostart::new(app)?,
        hidden: AtomicBool::new(std::env::args_os().any(|arg| arg == autostart::FLAG)),
        menu,
        status,
        login,
        background,
        channels,
    };
    desktop.refresh();
    app.manage(desktop);
    app.on_menu_event(|app, event| select(app, event.id().as_ref()));
    Ok(())
}

fn select(app: &AppHandle, id: &str) {
    let desktop = app.state::<Desktop>();
    match id {
        "open" => show_window(app),
        "check" => updates::check(app, desktop.preferences().channel),
        "quit" => app.exit(0),
        _ => {
            let result = desktop.apply(id);
            desktop.refresh();
            if let Err(error) = result {
                app.dialog()
                    .message(error.to_string())
                    .title(text::system().cannot_save)
                    .kind(MessageDialogKind::Error)
                    .show(|_| {});
            }
        }
    }
}

pub fn take_over_login(app: &AppHandle) {
    let desktop = app.state::<Desktop>();
    if let Err(error) = desktop.autostart.take_over() {
        tracing::warn!(%error, "cannot take over the start at login");
    }
    desktop.refresh();
}

/// Called once the window exists. It is still hidden then.
pub fn present(app: &AppHandle, address: SocketAddr) {
    if !app.state::<Desktop>().hidden.load(Ordering::Relaxed) {
        show_window(app);
    }
    let app = app.clone();
    async_runtime::spawn(async move {
        let desktop = app.state::<Desktop>();
        let version = &app.package_info().version;
        let _ = desktop
            .status
            .set_text(format!("GPROXY {version} - {address}"));
        // A panel can start after the other programs of the session.
        for _ in 0..30 {
            if tray_visible(&app).await {
                return;
            }
            if !desktop.hidden.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let Some(window) = app.get_webview_window(WINDOW) else {
            return;
        };
        if let Ok(menu) = Menu::with_items(&app, &[&desktop.menu]) {
            let _ = window.set_menu(menu);
        }
        if desktop.hidden.load(Ordering::Relaxed) {
            let _ = window.show();
            let _ = window.minimize();
        }
    });
}

pub fn show_window(app: &AppHandle) {
    // The gateway may still be starting. The window then opens visible.
    if let Some(desktop) = app.try_state::<Desktop>() {
        desktop.hidden.store(false, Ordering::Relaxed);
    }
    let Some(window) = app.get_webview_window(WINDOW) else {
        return;
    };
    // Wayland cannot restore a minimized window, but it opens a hidden one.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let _ = window.hide();
    }
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let app = window.app_handle().clone();
    // Closing the last window ends the program.
    if !app.state::<Desktop>().preferences().run_in_background {
        return;
    }
    api.prevent_close();
    let window = window.clone();
    async_runtime::spawn(async move {
        let _ = if tray_visible(&app).await {
            window.hide()
        } else {
            window.minimize()
        };
    });
}

/// Takes the program off the screen while requests in progress finish.
pub fn leave(app: &AppHandle) {
    if let Some(desktop) = app.try_state::<Desktop>() {
        desktop.hidden.store(true, Ordering::Relaxed);
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.hide();
    }
    drop(app.remove_tray_by_id(TRAY));
}

/// Without a tray, a hidden window could not be found again.
async fn tray_visible(app: &AppHandle) -> bool {
    if app.tray_by_id(TRAY).is_none() {
        return false;
    }
    #[cfg(target_os = "linux")]
    let visible = matches!(
        tokio::time::timeout(Duration::from_secs(2), panel_has_tray()).await,
        Ok(Ok(true))
    );
    #[cfg(not(target_os = "linux"))]
    let visible = true;
    visible
}

#[cfg(target_os = "linux")]
async fn panel_has_tray() -> zbus::Result<bool> {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let bus = zbus::Connection::session().await?;
    // A one-shot query needs no subscription or cache, especially when no
    // panel provides the service.
    let watcher: zbus::Proxy<'_> = zbus::proxy::Builder::new(&bus)
        .destination(WATCHER)?
        .path("/StatusNotifierWatcher")?
        .interface(WATCHER)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    watcher.get_property("IsStatusNotifierHostRegistered").await
}
