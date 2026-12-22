//! Restarting the desktop application from the console.
//!
//! [`crate::engine`] has no un-start, so a restart is a new process: Tauri
//! runs the exit handlers, which close the data plane's socket, releases the
//! single-instance lock and launches the application again with the same
//! arguments. Mobile shells never install the hook and so have no restart
//! route.

use std::sync::{Arc, OnceLock};

use gproxy_host_axum::{RestartService, UpdateFailure};

static RELAUNCH: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

#[cfg_attr(not(desktop), allow(dead_code))]
/// Remember how to relaunch. Called once, before the instance is assembled.
pub fn install<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let app = app.clone();
    let _ = RELAUNCH.set(Arc::new(move || app.request_restart()));
}

/// How to relaunch, when this process is an application that can.
pub fn relaunch() -> Option<Arc<dyn Fn() + Send + Sync>> {
    RELAUNCH.get().cloned()
}

/// The restart service, when this process is an application that can
/// relaunch itself.
pub fn service() -> Option<Arc<dyn RestartService>> {
    RELAUNCH
        .get()
        .map(|_| Arc::new(Relaunch) as Arc<dyn RestartService>)
}

struct Relaunch;

impl RestartService for Relaunch {
    fn mode(&self) -> String {
        "relaunch".to_owned()
    }

    fn restart(&self) -> Result<(), UpdateFailure> {
        let Some(relaunch) = RELAUNCH.get() else {
            return Err(UpdateFailure::configuration(
                "this host cannot restart itself",
            ));
        };
        // A quarter of a second late, so the console has its answer first.
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            relaunch();
        });
        Ok(())
    }
}
