//! The functions of `EntryAbility.ets` and the window of OpenHarmony.
#![allow(unsafe_code)]
use crate::{
    WINDOW, ipc,
    mobile::{self, FILES},
};
use cli::Result;
use napi_derive_ohos::napi;
use napi_ohos::{
    Status,
    bindgen_prelude::{FnArgs, Function},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use std::{
    ffi::{CString, c_char, c_int, c_uint},
    io::{self, Write},
    net::SocketAddr,
    sync::OnceLock,
};
use tauri::{AppHandle, Builder, WebviewUrl, WebviewWindowBuilder, Wry};

type Event = FnArgs<(String, String)>;
type Listener = ThreadsafeFunction<Event, (), Event, Status, false>;
static LISTENER: OnceLock<Listener> = OnceLock::new();

/// The WebView ignores the downloads of a page. The console calls this instead.
const FILES_SCRIPT: &str = "window.GproxyFiles = {
    save: (name, type, text) => void window.__TAURI_INTERNALS__.invoke('save_file', { name, text }),
}";

pub fn builder() -> Builder<Wry> {
    mobile::log(|| Log);
    // The runtime takes the ability when it is built.
    if let Ok(ability) = tauri::ohos::APP.lock()
        && let Some(files) = ability.as_ref().and_then(|ability| ability.base_path())
    {
        let _ = FILES.set(files.into());
    }
    Builder::default().invoke_handler(tauri::generate_handler![
        ipc::desktop_console_request,
        save_file
    ])
}

/// Links that open a new window go to the browser of the system.
pub fn window(app: &AppHandle) -> WebviewWindowBuilder<'_, Wry, AppHandle> {
    WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::default())
        .initialization_script(FILES_SCRIPT)
}

pub fn started(result: Result<SocketAddr>) {
    match result {
        Ok(address) => emit("started", address.to_string()),
        Err(error) => emit("failed", error.to_string()),
    }
}

#[tauri::command]
fn save_file(name: String, text: String) {
    emit(
        "save",
        serde_json::json!({ "name": name, "text": text }).to_string(),
    );
}

fn emit(event: &str, text: String) {
    if let Some(listener) = LISTENER.get() {
        listener.call(
            (event.to_owned(), text).into(),
            ThreadsafeFunctionCallMode::NonBlocking,
        );
    }
}

/// `listener` receives `started` with the address, `failed` with the reason, and
/// `save` with the name and the text of a file.
#[napi]
pub fn listen(listener: Function<'_, Event, ()>) -> napi_ohos::Result<()> {
    let listener = listener
        .build_threadsafe_function::<Event>()
        .callee_handled::<false>()
        .build()?;
    let _ = LISTENER.set(listener);
    Ok(())
}

/// The window cannot be separated from the gateway, so the process ends.
#[napi]
pub fn stop() {
    mobile::stop();
    std::process::exit(0);
}

#[link(name = "hilog_ndk.z")]
unsafe extern "C" {
    fn OH_LOG_Print(
        kind: c_int,
        level: c_int,
        domain: c_uint,
        tag: *const c_char,
        format: *const c_char,
        ...
    ) -> c_int;
}

struct Log;

impl Write for Log {
    /// Receives one line at a time.
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        const APP: c_int = 0;
        const INFO: c_int = 4;
        if let Ok(text) = CString::new(line.trim_ascii_end()) {
            // SAFETY: the format takes one string. All strings end with a zero
            // byte and outlive the call.
            unsafe {
                OH_LOG_Print(
                    APP,
                    INFO,
                    0,
                    c"gproxy".as_ptr(),
                    c"%{public}s".as_ptr(),
                    text.as_ptr(),
                )
            };
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
