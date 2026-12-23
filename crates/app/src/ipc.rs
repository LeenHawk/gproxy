//! The window calls only the management router. Its credential stays in the host.
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Request, header},
};
use gpmux_axum::Management;
use serde::{Deserialize, Serialize};

pub(super) struct Console {
    pub routes: Management,
    pub authorization: HeaderValue,
}

#[derive(Deserialize)]
struct ConsoleRequest {
    method: String,
    path: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    body: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConsoleResponse {
    status: u16,
    content_type: Option<String>,
    body: String,
}

#[tauri::command]
async fn desktop_console_request(
    console: tauri::State<'_, Console>,
    request: ConsoleRequest,
) -> Result<ConsoleResponse, String> {
    let mut builder = Request::builder()
        .method(request.method.as_str())
        .uri(request.path)
        .header(header::AUTHORIZATION, console.authorization.clone());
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
    let response = console.routes.dispatch(request).await;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .map_err(|error| error.to_string())?;
    let body = String::from_utf8(bytes.into()).map_err(|error| error.to_string())?;
    Ok(ConsoleResponse {
        status,
        content_type,
        body,
    })
}

pub(super) fn install<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    console: Console,
) -> tauri::Builder<R> {
    builder
        .manage(console)
        .invoke_handler(tauri::generate_handler![desktop_console_request])
}
