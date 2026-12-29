//! The desktop host: the CLI gateway and its console window in one process.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod desktop;
mod ipc;
mod takeover;
mod text;
mod updates;

use axum::http::HeaderValue;
use cli::{args::Options, config::Config, host, maintenance::Executable};
use std::{fmt::Display, net::SocketAddr, thread};
use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, async_runtime,
    webview::NewWindowResponse,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::{net::TcpListener, sync::oneshot};

const WINDOW: &str = "main";

fn main() -> tauri::Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_writer(std::io::stderr)
        .init();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == autostart::FLAG) {
                desktop::show_window(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![ipc::desktop_console_request])
        .on_window_event(desktop::on_window_event)
        .build(tauri::generate_context!())?;

    #[cfg(unix)]
    async_runtime::spawn(exit_on_signal(app.handle().clone()));
    let mut stop = None;
    let mut gateway = None;
    app.run(move |app, event| match event {
        RunEvent::Ready => {
            if let Err(error) = desktop::install(app) {
                return fail(app, &error);
            }
            let (sender, stopped) = oneshot::channel();
            let app = app.clone();
            stop = Some(sender);
            // The gateway future is not Send, so it keeps a thread of its own.
            gateway = Some(thread::spawn(|| {
                async_runtime::block_on(supervise(app, stopped));
            }));
        }
        // The event loop keeps running while requests in progress finish.
        // `supervise` then asks to exit again.
        RunEvent::ExitRequested { api, .. } => {
            if stop.take().is_some_and(|stop| stop.send(()).is_ok()) {
                api.prevent_exit();
                desktop::leave(app);
            }
        }
        // A restart or the end of the session does not wait, so this does.
        RunEvent::Exit => {
            if let Some(stop) = stop.take() {
                let _ = stop.send(());
            }
            if let Some(gateway) = gateway.take() {
                let _ = gateway.join();
            }
            #[cfg(windows)]
            updates::after_shutdown(app);
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => desktop::show_window(app),
        _ => {}
    });
    Ok(())
}

async fn supervise(app: AppHandle, stopped: oneshot::Receiver<()>) {
    match serve(&app, stopped).await {
        Ok(()) => app.exit(0),
        Err(error) => fail(&app, &error),
    }
}

fn fail(app: &AppHandle, error: &dyn Display) {
    tracing::error!(%error, "the gateway stopped");
    // Not blocking: during exit the event loop no longer shows dialogs.
    let handle = app.clone();
    app.dialog()
        .message(error.to_string())
        .title(text::system().cannot_run)
        .kind(MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

/// Runs until `stopped` resolves and in-flight requests have finished.
async fn serve(app: &AppHandle, stopped: oneshot::Receiver<()>) -> cli::Result<()> {
    let dir = app.path().app_config_dir()?;
    takeover::run(app, &dir).await?;
    let mut config = Config::desktop(Options::from_env()?, &dir)?;
    if config.public_base_url.is_none() {
        config.port = free_address(config.listen()).await.port();
    }
    let executable = Executable::desktop(&config)?;
    let instance = host::start(config, Some(executable.hook())).await?;
    let mut authorization = HeaderValue::from_str(instance.authorization())?;
    authorization.set_sensitive(true);
    app.manage(ipc::Console::new(ipc::Access {
        routes: instance.management(),
        authorization,
    }));
    open_window(app, instance.address())?;
    desktop::present(app, instance.address());
    instance
        .serve(async {
            let _ = stopped.await;
            app.state::<ipc::Console>().close();
        })
        .await
}

/// Another gateway may hold the port. The next nine are tried, and the window
/// title shows the result. If all are taken, startup reports the first.
async fn free_address(listen: SocketAddr) -> SocketAddr {
    let first = listen.port();
    for port in first..=first.saturating_add(9) {
        let address = SocketAddr::new(listen.ip(), port);
        if TcpListener::bind(address).await.is_ok() {
            return address;
        }
    }
    listen
}

fn open_window(app: &AppHandle, address: SocketAddr) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::default())
        .title(format!("GPROXY - {address}"))
        .inner_size(1280.0, 800.0)
        .min_inner_size(400.0, 480.0)
        .visible(false)
        .zoom_hotkeys_enabled(true)
        .enable_clipboard_access()
        .on_navigation(is_console)
        // Vendor sign-in pages open in the system browser.
        .on_new_window(|url, _| {
            if matches!(url.scheme(), "http" | "https")
                && let Err(error) = open::that_detached(url.as_str())
            {
                tracing::warn!(%error, "cannot open the system browser");
            }
            NewWindowResponse::Deny
        })
        .build()?;
    Ok(())
}

/// The origin Tauri gives embedded files.
fn is_console(url: &Url) -> bool {
    if cfg!(windows) {
        url.scheme() == "http" && url.host_str() == Some("tauri.localhost")
    } else {
        url.scheme() == "tauri" && url.host_str() == Some("localhost")
    }
}

#[cfg(unix)]
async fn exit_on_signal(app: AppHandle) {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut interrupt), Ok(mut terminate)) = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
    ) else {
        tracing::warn!("cannot listen for stop signals");
        return;
    };
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
    }
    app.exit(0);
}
