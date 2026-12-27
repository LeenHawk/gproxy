//! Revision 2026-07-28 has no handshake: every request carries its own
//! context. Older servers are opened with `initialize` and addressed by a
//! session ID. [open] finds out which one a server speaks.
use crate::{
    NAME, Tool,
    http::{self as wire, HttpError},
};
use gyrcora_client::OutboundClient;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const STATELESS: &str = "2026-07-28";
/// The newest revision with the handshake.
const SESSION: &str = "2025-11-25";
const SESSION_ID: &str = "mcp-session-id";
const LIMIT: usize = 16 << 20;
/// Each POST carries one request.
const REQUEST_ID: u64 = 1;

/// One server with the headers of one credential.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub client: &'a dyn OutboundClient,
    pub address: &'a str,
    pub headers: &'a HeaderMap,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "revision", rename_all = "snake_case")]
pub enum Mode {
    Stateless,
    /// A server may run sessions without issuing an ID.
    Session {
        id: Option<String>,
        version: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("the server refused the credential")]
    Unauthorized,
    #[error("the server ended the session")]
    SessionExpired,
    #[error("the server answered {0}")]
    Status(StatusCode),
    #[error("invalid answer from the server: {0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Http(#[from] HttpError),
}

/// The `result` of a JSON-RPC response, or its `error` object.
pub type Answer = Result<Value, Value>;

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    response: Option<Value>,
}

impl Reply {
    fn answer(self) -> Result<Answer, CallError> {
        let Some(mut response) = self.response else {
            return Err(if self.status.is_success() {
                CallError::Invalid("no response to the request")
            } else {
                CallError::Status(self.status)
            });
        };
        if let Some(error) = response.get_mut("error").map(Value::take) {
            return Ok(Err(error));
        }
        Ok(Ok(response["result"].take()))
    }
}

fn is_response(message: &Value) -> bool {
    message["id"] == REQUEST_ID
        && (message.get("result").is_some() || message.get("error").is_some())
}

/// Finds the response in an event stream. Progress and logging messages in
/// front of it are dropped.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
}

impl Events {
    fn push(&mut self, chunk: &[u8]) -> Option<Value> {
        for &byte in chunk {
            if byte != b'\n' {
                self.line.push(byte);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = line.strip_suffix(b"\r").unwrap_or(&line);
            if line.is_empty() {
                let data = std::mem::take(&mut self.data);
                let message = serde_json::from_slice(&data).ok().filter(is_response);
                if message.is_some() {
                    return message;
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            }
        }
        None
    }
}

async fn send(
    target: Target<'_>,
    method: Method,
    extra: &[(&'static str, &str)],
    body: Option<Value>,
) -> Result<Reply, CallError> {
    let mut headers = target.headers.clone();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );
    if body.is_some() {
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }
    for (name, value) in extra {
        let value = HeaderValue::from_str(value)
            .map_err(|_| CallError::Invalid("a value cannot be sent as a header"))?;
        headers.insert(HeaderName::from_static(name), value);
    }
    let body = body.map(|body| body.to_string()).unwrap_or_default();
    let reply = wire::send(
        target.client,
        method,
        target.address,
        headers,
        body.into_bytes(),
    )
    .await?;
    if reply.status == StatusCode::UNAUTHORIZED {
        return Err(CallError::Unauthorized);
    }
    let streams = reply
        .headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"text/event-stream"));
    let response = if streams {
        let mut events = Events::default();
        wire::chunks(reply.body, LIMIT, |chunk| events.push(chunk)).await?
    } else {
        let body = wire::whole(reply.body, LIMIT).await?;
        serde_json::from_slice(&body).ok().filter(is_response)
    };
    Ok(Reply {
        status: reply.status,
        headers: reply.headers,
        response,
    })
}

fn message(method: &str, params: Value) -> Option<Value> {
    Some(json!({"jsonrpc": "2.0", "id": REQUEST_ID, "method": method, "params": params}))
}

fn client_info() -> Value {
    json!({"name": NAME, "version": env!("CARGO_PKG_VERSION")})
}

pub async fn open(target: Target<'_>) -> Result<Mode, CallError> {
    match stateless(target, None, "server/discover", json!({})).await {
        Ok(Ok(result)) => {
            let versions = result["supportedVersions"].as_array();
            if versions.is_some_and(|all| all.iter().any(|version| version == STATELESS)) {
                return Ok(Mode::Stateless);
            }
        }
        Ok(Err(_)) | Err(CallError::Status(_) | CallError::Invalid(_)) => {}
        Err(error) => return Err(error),
    }
    initialize(target).await
}

async fn initialize(target: Target<'_>) -> Result<Mode, CallError> {
    let params = json!({
        "protocolVersion": SESSION,
        "capabilities": {},
        "clientInfo": client_info(),
    });
    let reply = send(target, Method::POST, &[], message("initialize", params)).await?;
    let id = reply
        .headers
        .get(SESSION_ID)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let result = reply
        .answer()?
        .map_err(|_| CallError::Invalid("the server refused to initialize"))?;
    let version = result["protocolVersion"]
        .as_str()
        .ok_or(CallError::Invalid("no protocol version"))?
        .to_owned();
    let mode = Mode::Session { id, version };
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let reply = send(target, Method::POST, &address(&mode), Some(initialized)).await?;
    if !reply.status.is_success() {
        return Err(CallError::Status(reply.status));
    }
    Ok(mode)
}

fn address(mode: &Mode) -> Vec<(&'static str, &str)> {
    let Mode::Session { id, version } = mode else {
        return Vec::new();
    };
    let mut headers = vec![("mcp-protocol-version", version.as_str())];
    headers.extend(id.as_deref().map(|id| (SESSION_ID, id)));
    headers
}

/// `capabilities` are those the caller declared in its own request.
pub async fn request(
    target: Target<'_>,
    mode: &Mode,
    capabilities: Option<&Value>,
    method: &str,
    mut params: Value,
) -> Result<Answer, CallError> {
    let Mode::Session { id, .. } = mode else {
        return stateless(target, capabilities, method, params).await;
    };
    // The handshake settled these, and a server refuses a contradiction.
    if let Some(meta) = params.get_mut("_meta").and_then(Value::as_object_mut) {
        for key in [
            "protocolVersion",
            "clientInfo",
            "clientCapabilities",
            "logLevel",
        ] {
            meta.remove(&format!("io.modelcontextprotocol/{key}"));
        }
    }
    let body = message(method, params);
    let reply = send(target, Method::POST, &address(mode), body).await?;
    if id.is_some() && reply.status == StatusCode::NOT_FOUND {
        return Err(CallError::SessionExpired);
    }
    reply.answer()
}

async fn stateless(
    target: Target<'_>,
    capabilities: Option<&Value>,
    method: &str,
    mut params: Value,
) -> Result<Answer, CallError> {
    if !params.is_object() {
        params = json!({});
    }
    let meta = &mut params["_meta"];
    if !meta.is_object() {
        *meta = json!({});
    }
    meta["io.modelcontextprotocol/protocolVersion"] = STATELESS.into();
    meta["io.modelcontextprotocol/clientInfo"] = client_info();
    meta["io.modelcontextprotocol/clientCapabilities"] =
        capabilities.cloned().unwrap_or_else(|| json!({}));
    let tool = params["name"].as_str().map(str::to_owned);
    let mut headers = vec![("mcp-protocol-version", STATELESS), ("mcp-method", method)];
    if let Some(tool) = tool.as_deref().filter(|_| method == "tools/call") {
        headers.push(("mcp-name", tool));
    }
    send(target, Method::POST, &headers, message(method, params))
        .await?
        .answer()
}

/// A server may refuse to end a session or have forgotten it.
pub async fn close(target: Target<'_>, mode: &Mode) {
    if matches!(mode, Mode::Session { id: Some(_), .. }) {
        let _ = send(target, Method::DELETE, &address(mode), None).await;
    }
}

/// The tools of one page and the cursor of the next one.
pub fn tools_page(mut result: Value) -> Result<(Vec<Tool>, Option<String>), CallError> {
    let next = result["nextCursor"].as_str().map(str::to_owned);
    let Value::Array(tools) = result["tools"].take() else {
        return Err(CallError::Invalid("tools/list has no tools"));
    };
    Ok((tools.into_iter().filter_map(Tool::new).collect(), next))
}
