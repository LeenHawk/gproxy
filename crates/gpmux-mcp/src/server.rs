//! The endpoint for callers. It serves tools only and answers each request
//! with one JSON body. A caller of revision 2026-07-28 names it in each
//! request, others open with `initialize` and receive a session ID.
use crate::{
    NAME,
    client::{Answer, STATELESS},
};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};

pub const SESSION_ID: &str = "mcp-session-id";
const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
/// Short, because the list follows the caller's permissions.
const TOOLS_TTL_MS: u64 = 60_000;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;

#[derive(Debug)]
pub enum Inbound {
    /// The revision to answer with.
    Initialize(&'static str),
    Discover,
    Ping,
    ListTools,
    /// `params` are handed on as they are.
    CallTool {
        name: String,
        params: Value,
    },
    Unknown(String),
    Notification,
}

#[derive(Debug)]
pub struct Request {
    pub id: Value,
    pub stateless: bool,
    /// The client capabilities declared in this request.
    pub capabilities: Option<Value>,
    pub inbound: Inbound,
}

#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Option<Value>,
}

impl Reply {
    pub fn empty(status: StatusCode) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: None,
        }
    }

    fn json(status: StatusCode, body: Value) -> Self {
        let mut reply = Self::empty(status);
        reply.headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        reply.body = Some(body);
        reply
    }

    fn error(status: StatusCode, id: &Value, code: i64, message: &str) -> Self {
        let error = json!({"code": code, "message": message});
        Self::json(status, json!({"jsonrpc": "2.0", "id": id, "error": error}))
    }

    /// Also the answer for a tool that the caller must not use.
    pub fn unknown_tool(id: &Value, name: &str) -> Self {
        let message = format!("Unknown tool: {name}");
        Self::error(StatusCode::OK, id, INVALID_PARAMS, &message)
    }

    /// Never carries an authentication challenge. The caller has nothing to
    /// sign in to.
    pub fn bad_gateway(id: &Value, message: &str) -> Self {
        Self::error(StatusCode::BAD_GATEWAY, id, INTERNAL_ERROR, message)
    }

    pub fn invalid(id: &Value, message: &str) -> Self {
        Self::error(StatusCode::BAD_REQUEST, id, INVALID_REQUEST, message)
    }

    pub fn with_session(mut self, session: &str) -> Self {
        if let Ok(value) = HeaderValue::from_str(session) {
            self.headers.insert(SESSION_ID, value);
        }
        self
    }
}

pub fn session(headers: &HeaderMap) -> Option<&str> {
    headers.get(SESSION_ID)?.to_str().ok()
}

/// The error is the answer to a body that is not a JSON-RPC request.
pub fn read(headers: &HeaderMap, body: &[u8]) -> Result<Request, Box<Reply>> {
    let mut message: Value = serde_json::from_slice(body).map_err(|_| {
        let status = StatusCode::BAD_REQUEST;
        Box::new(Reply::error(
            status,
            &Value::Null,
            PARSE_ERROR,
            "invalid JSON",
        ))
    })?;
    let id = message["id"].take();
    let params = message
        .get_mut("params")
        .map_or_else(|| json!({}), Value::take);
    let meta = |key: &str| params.pointer(&format!("/_meta/io.modelcontextprotocol~1{key}"));
    let version = meta("protocolVersion").and_then(Value::as_str).or_else(|| {
        let header = headers.get("mcp-protocol-version")?;
        header.to_str().ok()
    });
    let stateless = version.is_some_and(|version| version >= STATELESS);
    let capabilities = meta("clientCapabilities").cloned();
    let answer = message.get("result").is_some() || message.get("error").is_some();
    let inbound = match message.get("method").and_then(Value::as_str) {
        None if answer => Inbound::Notification,
        None => return Err(Box::new(Reply::invalid(&id, "not a JSON-RPC request"))),
        Some(_) if id.is_null() => Inbound::Notification,
        Some("initialize") => {
            let requested = params["protocolVersion"].as_str();
            let known = VERSIONS.into_iter().find(|v| Some(*v) == requested);
            Inbound::Initialize(known.unwrap_or(VERSIONS[VERSIONS.len() - 1]))
        }
        Some("server/discover") => Inbound::Discover,
        Some("ping") => Inbound::Ping,
        Some("tools/list") => Inbound::ListTools,
        Some("tools/call") => match params["name"].as_str() {
            Some(name) => Inbound::CallTool {
                name: name.to_owned(),
                params,
            },
            None => return Err(Box::new(Reply::invalid(&id, "tools/call names no tool"))),
        },
        Some(other) => Inbound::Unknown(other.to_owned()),
    };
    Ok(Request {
        id,
        stateless,
        capabilities,
        inbound,
    })
}

impl Request {
    fn result(&self, result: Value) -> Reply {
        let body = json!({"jsonrpc": "2.0", "id": self.id, "result": result});
        Reply::json(StatusCode::OK, body)
    }

    pub fn initialize(&self, version: &str) -> Reply {
        self.result(json!({
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": server_info(),
        }))
    }

    pub fn discover(&self) -> Reply {
        let mut versions = VERSIONS.to_vec();
        versions.push(STATELESS);
        self.result(json!({
            "resultType": "complete",
            "supportedVersions": versions,
            "capabilities": {"tools": {}},
            "ttlMs": 3_600_000,
            "cacheScope": "public",
            "_meta": {"io.modelcontextprotocol/serverInfo": server_info()},
        }))
    }

    pub fn pong(&self) -> Reply {
        self.result(if self.stateless {
            json!({"resultType": "complete"})
        } else {
            json!({})
        })
    }

    pub fn unknown_method(&self, method: &str) -> Reply {
        let message = format!("Method not found: {method}");
        Reply::error(StatusCode::OK, &self.id, METHOD_NOT_FOUND, &message)
    }

    pub fn tools(&self, tools: Vec<Value>) -> Reply {
        let mut result = json!({"tools": tools});
        if self.stateless {
            result["resultType"] = "complete".into();
            result["ttlMs"] = TOOLS_TTL_MS.into();
            result["cacheScope"] = "private".into();
        }
        self.result(result)
    }

    pub fn call(&self, answer: Answer) -> Reply {
        let mut result = match answer {
            Ok(result) => result,
            Err(error) => {
                let body = json!({"jsonrpc": "2.0", "id": self.id, "error": error});
                return Reply::json(StatusCode::OK, body);
            }
        };
        let Some(fields) = result.as_object_mut() else {
            return Reply::bad_gateway(&self.id, "the server returned an invalid result");
        };
        if self.stateless {
            fields
                .entry("resultType")
                .or_insert_with(|| "complete".into());
        } else if fields
            .remove("resultType")
            .is_some_and(|kind| kind != "complete")
        {
            // Older revisions have no other answers than a complete one.
            return Reply::bad_gateway(&self.id, "the tool needs a client of MCP 2026-07-28");
        }
        self.result(result)
    }
}

fn server_info() -> Value {
    json!({"name": NAME, "version": env!("CARGO_PKG_VERSION")})
}
