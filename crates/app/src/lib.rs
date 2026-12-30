//! The gateway and its console window in one process.
#![cfg(feature = "desktop")]
#![deny(unsafe_code)]

#[cfg(not(phone))]
mod autostart;
#[cfg(not(phone))]
mod desktop;
mod gateway;
#[cfg(not(phone))]
mod host;
mod ipc;
#[cfg(phone)]
mod mobile;
#[cfg(phone)]
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(target_env = "ohos", path = "ohos.rs")]
mod platform;
mod takeover;
#[cfg(not(phone))]
mod text;
#[cfg(not(phone))]
mod updates;

#[cfg(not(phone))]
pub use host::run;

const WINDOW: &str = "main";

/// The origin Tauri gives embedded files.
#[cfg(not(target_env = "ohos"))]
fn is_console(url: &tauri::Url) -> bool {
    if cfg!(any(windows, target_os = "android")) {
        url.scheme() == "http" && url.host_str() == Some("tauri.localhost")
    } else {
        url.scheme() == "tauri" && url.host_str() == Some("localhost")
    }
}
