//! The window calls only the management router. Its credential stays in the host.
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Request, header},
};
use gpmux_axum::Management;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, PoisonError};

#[derive(Clone)]
pub struct Access {
    pub routes: Management,
    pub authorization: HeaderValue,
}

/// Empty once the gateway stops. The routes keep its log writer open.
pub struct Console(Mutex<Option<Access>>);

impl Console {
    pub fn new(access: Access) -> Self {
        Self(Mutex::new(Some(access)))
    }

    pub fn close(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    fn access(&self) -> Result<Access, String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| "the gateway is stopping".into())
    }
}

#[derive(Deserialize)]
pub struct ConsoleRequest {
    method: String,
    path: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    body: Option<String>,
}

#[derive(Serialize)]
pub struct ConsoleResponse {
    status: u16,
    body: String,
}

/// `capabilities/console.json` limits this command to the main window.
#[tauri::command]
pub async fn desktop_console_request(
    console: tauri::State<'_, Console>,
    request: ConsoleRequest,
) -> Result<ConsoleResponse, String> {
    let access = console.access()?;
    let request = authorize(access.authorization, request)?;
    let response = access.routes.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .map_err(|error| error.to_string())?;
    let body = String::from_utf8(bytes.into()).map_err(|error| error.to_string())?;
    Ok(ConsoleResponse { status, body })
}

fn authorize(authorization: HeaderValue, request: ConsoleRequest) -> Result<Request<Body>, String> {
    let mut builder = Request::builder()
        .method(request.method.as_str())
        .uri(request.path)
        .header(header::AUTHORIZATION, authorization);
    for (name, value) in request.headers {
        if name.eq_ignore_ascii_case("accept")
            || name.eq_ignore_ascii_case("content-type")
            || name.eq_ignore_ascii_case(gpmux_axum::ORGANIZATION_HEADER)
        {
            builder = builder.header(name, value);
        }
    }
    let request = builder
        .body(Body::from(request.body.unwrap_or_default()))
        .map_err(|error| error.to_string())?;
    // Login would hand the window a session token.
    let path = request.uri().path();
    if !path.starts_with("/admin/api/") || path == "/admin/api/operator/login" {
        return Err("this path is not available to the window".into());
    }
    Ok(request)
}
