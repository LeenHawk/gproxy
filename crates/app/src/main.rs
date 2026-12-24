//! The desktop host: the CLI gateway and its console window in one process.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;

use axum::http::HeaderValue;
use cli::{config::Config, host};
use std::{net::SocketAddr, thread};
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
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window(WINDOW) {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![ipc::desktop_console_request])
        .build(tauri::generate_context!())?;

    #[cfg(unix)]
    async_runtime::spawn(exit_on_signal(app.handle().clone()));
    let (stop, stopped) = oneshot::channel();
    let handle = app.handle().clone();
    // The gateway future is not Send, so it keeps a thread of its own.
    let gateway = thread::spawn(|| async_runtime::block_on(supervise(handle, stopped)));
    let mut running = Some((stop, gateway));
    app.run(move |_, event| {
        // The process ends after this event, so requests are drained here.
        if let RunEvent::Exit = event
            && let Some((stop, gateway)) = running.take()
        {
            let _ = stop.send(());
            let _ = gateway.join();
        }
    });
    Ok(())
}

async fn supervise(app: AppHandle, stopped: oneshot::Receiver<()>) {
    let Err(error) = serve(&app, stopped).await else {
        return;
    };
    tracing::error!(%error, "the gateway stopped");
    // Not blocking: during exit the event loop no longer shows dialogs.
    let handle = app.clone();
    app.dialog()
        .message(error.to_string())
        .title("gpmux cannot run")
        .kind(MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

/// Runs until `stopped` resolves and in-flight requests have finished.
async fn serve(app: &AppHandle, stopped: oneshot::Receiver<()>) -> cli::Result<()> {
    let mut config = Config::desktop(&app.path().app_config_dir()?)?;
    if config.public_url.is_none() {
        config.listen = free_address(config.listen).await;
    }
    let instance = host::start(config).await?;
    let mut authorization = HeaderValue::from_str(instance.authorization())?;
    authorization.set_sensitive(true);
    app.manage(ipc::Console::new(ipc::Access {
        routes: instance.management(),
        authorization,
    }));
    open_window(app, instance.address())?;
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
        .title(format!("gpmux - {address}"))
        .inner_size(1280.0, 800.0)
        .min_inner_size(400.0, 480.0)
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
