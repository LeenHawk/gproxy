//! The system keeps the process alive for the gateway. The window shows the
//! gateway that runs in the process.
use crate::{
    gateway,
    ipc::{Access, Console},
    platform, takeover,
};
use cli::Result;
use std::{
    io,
    net::SocketAddr,
    panic,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc},
    thread::{self, JoinHandle},
};
use tauri::{AppHandle, Manager, RunEvent, WebviewWindowBuilder, Wry, async_runtime};
use tokio::sync::oneshot;

/// The private directory of the application.
pub static FILES: OnceLock<PathBuf> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();
static GATEWAY: Mutex<Option<Gateway>> = Mutex::new(None);

struct Gateway {
    access: Access,
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    worker: JoinHandle<()>,
}

/// Both systems keep a log, and nobody sees the standard error.
pub fn log<W: io::Write + 'static>(writer: fn() -> W) {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .without_time()
        .with_writer(writer)
        .try_init();
    panic::set_hook(Box::new(|panic| tracing::error!("{panic}")));
}

fn running() -> MutexGuard<'static, Option<Gateway>> {
    GATEWAY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The first call starts the gateway, and the others wait for it.
pub fn start() -> Result<(Access, SocketAddr)> {
    let mut running = running();
    if let Some(gateway) = running.as_ref().filter(|it| !it.worker.is_finished()) {
        return Ok((gateway.access.clone(), gateway.address));
    }
    let files = FILES.get().ok_or("the application has no directory")?;
    let (stop, stopped) = oneshot::channel();
    let (sender, started) = mpsc::channel();
    // The gateway future is not Send, so it keeps a thread of its own.
    let worker = thread::spawn(move || async_runtime::block_on(serve(files, sender, stopped)));
    let (access, address) = started.recv()??;
    *running = Some(Gateway {
        access: access.clone(),
        address,
        stop,
        worker,
    });
    Ok((access, address))
}

async fn serve(
    files: &Path,
    started: mpsc::Sender<Result<(Access, SocketAddr)>>,
    stopped: oneshot::Receiver<()>,
) {
    let dir = files.join("v5");
    let opened = async {
        takeover::run([files.join("gproxy")], &dir).await?;
        gateway::start(&dir).await
    };
    let (instance, access) = match opened.await {
        Ok(opened) => opened,
        Err(error) => {
            tracing::error!(%error, "the gateway did not start");
            let _ = started.send(Err(error));
            return;
        }
    };
    let _ = started.send(Ok((access, instance.address())));
    drop(started);
    let stopped = async {
        let _ = stopped.await;
    };
    if let Err(error) = instance.serve(stopped).await {
        tracing::error!(%error, "the gateway stopped");
    }
}

pub fn stop() {
    let Some(gateway) = running().take() else {
        return;
    };
    drop(gateway.access);
    if let Some(console) = APP.get().and_then(|app| app.try_state::<Console>()) {
        console.close();
    }
    let _ = gateway.stop.send(());
    let _ = gateway.worker.join();
}

/// The system calls this once in a process.
#[tauri::mobile_entry_point]
fn window() {
    let app = platform::builder().build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(error) => return tracing::error!(%error, "cannot open the window"),
    };
    app.run(|app, event| match event {
        RunEvent::Ready => {
            let _ = APP.set(app.clone());
            show(app, |window| window);
        }
        #[cfg(target_os = "android")]
        RunEvent::ActivityRequested { activity_id, .. } => {
            show(app, move |window| window.activity_id(activity_id));
        }
        // The gateway outlives its window.
        RunEvent::ExitRequested { api, .. } => api.prevent_exit(),
        _ => {}
    });
}

type Window<'a> = WebviewWindowBuilder<'a, Wry, AppHandle>;

/// The window opens when the gateway runs.
fn show(app: &AppHandle, place: impl FnOnce(Window) -> Window + Send + 'static) {
    let app = app.clone();
    thread::spawn(move || {
        let started = start();
        if let Ok((access, _)) = &started {
            app.manage(Console::new(access.clone()));
            if let Err(error) = place(platform::window(&app)).build() {
                tracing::error!(%error, "cannot open the window");
            }
        }
        platform::started(started.map(|(_, address)| address));
    });
}
