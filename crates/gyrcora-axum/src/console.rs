//! Read-only web UI. Management and proxy routes keep their own authentication.
mod custom;
pub use custom::{ConsoleBundle, CustomConsole};

use crate::Server;
use axum::{
    body::Bytes,
    extract::{Path, RawQuery},
    http::{HeaderMap, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Redirect, Response},
    routing::get,
};
use std::sync::Arc;

/// Desktop IPC uses the same path, JSON and authorization as HTTP.
#[derive(serde::Deserialize)]
#[cfg_attr(feature="ts",derive(ts_rs::TS),ts(optional_fields=nullable))]
pub struct ConsoleRequest {
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

#[derive(serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ConsoleResponse {
    pub status: u16,
    pub body: String,
}

type Assets = fn(&str) -> Option<(&'static str, &'static [u8])>;

/// A browser with this cookie gets the built-in console, so that an uploaded
/// one that does not work can be removed.
const COOKIE: &str = "gyrcora_console=builtin";

impl Server {
    /// A separate asset namespace avoids shadowing unknown API routes.
    pub fn with_console(mut self, asset: Assets, custom: Arc<CustomConsole>) -> Self {
        let home = || async { Redirect::temporary("/console/") };
        let index = {
            let custom = custom.clone();
            move |RawQuery(query): RawQuery, headers: HeaderMap| async move {
                match query.as_deref() {
                    Some("console=builtin") => {
                        choose(&format!("{COOKIE}; Path=/console/; SameSite=Lax"))
                    }
                    Some("console=custom") => {
                        choose(&format!("{COOKIE}; Path=/console/; Max-Age=0"))
                    }
                    _ => serve(asset, &custom, &headers, "index.html").await,
                }
            }
        };
        let file = move |Path(path): Path<String>, headers: HeaderMap| async move {
            serve(asset, &custom, &headers, &path).await
        };
        self.router = self
            .router
            .route("/", get(home))
            .route("/console", get(home))
            .route("/console/", get(index))
            .route("/console/{*path}", get(file));
        self
    }
}

fn choose(cookie: &str) -> Response {
    let cookie = AppendHeaders([(header::SET_COOKIE, cookie)]);
    (cookie, Redirect::to("/console/")).into_response()
}

fn builtin(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .any(|cookie| cookie.trim() == COOKIE)
}

async fn serve(asset: Assets, custom: &CustomConsole, headers: &HeaderMap, path: &str) -> Response {
    if custom.installed() && !builtin(headers) {
        // Its own router may use any path without an extension.
        let page = path
            .rsplit('/')
            .next()
            .is_some_and(|name| !name.contains('.'));
        let path = if page { "index.html" } else { path };
        return match custom.read(path).await {
            Some(bytes) => respond("no-cache", custom::mime(path), bytes.into()),
            None => StatusCode::NOT_FOUND.into_response(),
        };
    }
    let Some((mime, bytes)) = asset(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let policy = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    respond(policy, mime, Bytes::from_static(bytes))
}

fn respond(policy: &'static str, mime: &'static str, bytes: Bytes) -> Response {
    /// The fonts that can be chosen in the settings.
    macro_rules! fonts {
        () => {
            "https://registry.npmmirror.com/@fontsource-variable/ \
             https://registry.npmmirror.com/lxgw-wenkai-webfont/ \
             https://cdn.jsdelivr.net/npm/@fontsource-variable/ \
             https://cdn.jsdelivr.net/npm/lxgw-wenkai-webfont@1.7.0/; "
        };
    }
    const CSP: &str = concat!(
        "default-src 'self'; img-src 'self' data: blob:; ",
        "style-src 'self' 'unsafe-inline' ",
        fonts!(),
        "font-src 'self' ",
        fonts!(),
        "object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
    );
    let headers = [
        (header::CONTENT_TYPE, mime),
        (header::CACHE_CONTROL, policy),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, CSP),
    ];
    (headers, bytes).into_response()
}
