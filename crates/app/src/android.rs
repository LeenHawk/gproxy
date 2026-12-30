//! The functions of `Gateway.kt` and the window of Android.
#![allow(unsafe_code)]
use crate::{
    WINDOW, ipc, is_console,
    mobile::{self, FILES},
};
use cli::{Result, update};
use jni::{
    JNIEnv,
    objects::{JObject, JString},
    sys::jstring,
};
use std::{
    ffi::{CString, c_char, c_int},
    fs,
    io::{self, Write},
    net::SocketAddr,
    path::PathBuf,
    ptr, thread,
};
use tauri::{AppHandle, Builder, WebviewUrl, WebviewWindowBuilder, Wry, async_runtime};
use tauri_plugin_opener::OpenerExt;

pub fn builder() -> Builder<Wry> {
    // Its script would open links with a command that the console may not call.
    let opener = tauri_plugin_opener::Builder::new()
        .open_js_links_on_click(false)
        .build();
    Builder::default()
        .plugin(opener)
        .invoke_handler(tauri::generate_handler![ipc::desktop_console_request])
}

pub fn window(app: &AppHandle) -> WebviewWindowBuilder<'_, Wry, AppHandle> {
    let opener = app.clone();
    // Vendor sign-in pages open in the browser of the system.
    WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::default()).on_navigation(move |url| {
        let console = is_console(url);
        if !console && matches!(url.scheme(), "http" | "https") {
            let (opener, url) = (opener.clone(), url.to_string());
            // It waits for the thread that calls this.
            thread::spawn(move || {
                if let Err(error) = opener.opener().open_url(url, None::<&str>) {
                    tracing::warn!(%error, "cannot open the browser");
                }
            });
        }
        console
    })
}

/// The service and the activity ask for the result themselves.
pub fn started(_: Result<SocketAddr>) {}

async fn download(channel: &str, to: PathBuf) -> Result<Option<String>> {
    let channel = update::Channel::parse(channel)?;
    let Some(update) = update::check(channel, None).await? else {
        return Ok(None);
    };
    let file = update.download("-tauri-apk", ".apk").await?;
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    file.persist(to)?;
    Ok(Some(update.version().to_owned()))
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

struct Log;

impl Write for Log {
    /// Receives one line at a time.
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        const INFO: c_int = 4;
        if let Ok(text) = CString::new(line.trim_ascii_end()) {
            // SAFETY: both strings end with a zero byte and outlive the call.
            unsafe { __android_log_write(INFO, c"gproxy".as_ptr(), text.as_ptr()) };
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// An error becomes an exception of the caller.
fn answer(env: &mut JNIEnv, result: Result<Option<String>>) -> jstring {
    let text = match result {
        Ok(Some(text)) => env.new_string(text).map_err(|error| error.to_string()),
        Ok(None) => return ptr::null_mut(),
        Err(error) => Err(error.to_string()),
    };
    match text {
        Ok(text) => text.into_raw(),
        Err(error) => {
            let _ = env.throw_new("java/lang/Exception", error);
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_leenhawk_gproxy_desktop_Gateway_open(
    mut env: JNIEnv,
    _: JObject,
    files: JString,
) {
    mobile::log(|| Log);
    if let Ok(files) = env.get_string(&files) {
        let _ = FILES.set(String::from(files).into());
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_leenhawk_gproxy_desktop_Gateway_start(
    mut env: JNIEnv,
    _: JObject,
) -> jstring {
    let started = mobile::start().map(|(_, address)| Some(address.to_string()));
    answer(&mut env, started)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_leenhawk_gproxy_desktop_Gateway_stop(_: JNIEnv, _: JObject) {
    mobile::stop();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_leenhawk_gproxy_desktop_Gateway_download(
    mut env: JNIEnv,
    _: JObject,
    channel: JString,
    to: JString,
) -> jstring {
    let arguments = env
        .get_string(&channel)
        .map(String::from)
        .and_then(|channel| Ok((channel, String::from(env.get_string(&to)?))));
    let downloaded = arguments
        .map_err(Into::into)
        .and_then(|(channel, to)| async_runtime::block_on(download(&channel, to.into())));
    answer(&mut env, downloaded)
}
