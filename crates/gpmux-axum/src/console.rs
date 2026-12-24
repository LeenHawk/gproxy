//! Read-only web UI. Management and proxy routes keep their own authentication.
use crate::Server;
use axum::{
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};

type Assets = fn(&str) -> Option<(&'static str, &'static [u8])>;

impl Server {
    /// A separate asset namespace avoids shadowing unknown API routes.
    pub fn with_console(mut self, asset: Assets) -> Self {
        let home = || async { Redirect::temporary("/console/") };
        self.router = self
            .router
            .route("/", get(home))
            .route("/console", get(home))
            .route(
                "/console/",
                get(move || async move { serve(asset, "index.html") }),
            )
            .route(
                "/console/{*path}",
                get(move |Path(path): Path<String>| async move { serve(asset, &path) }),
            );
        self
    }
}

fn serve(asset: Assets, path: &str) -> Response {
    let Some((mime, bytes)) = asset(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let policy = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    const CSP: &str = concat!(
        "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; ",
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
