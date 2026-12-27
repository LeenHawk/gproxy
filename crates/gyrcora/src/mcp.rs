//! Serves the tools of the configured MCP servers. Callers present their
//! gateway key only. Signing in to a server is the operator's business.
mod sign_in;
mod vault;

pub use gyrcora_mcp::{Nature, Tool, oauth::Token, server::Reply, tool::MAX_SERVER_ID};
pub use sign_in::{CredentialKind, SaveCredential, SignInStarted, StoredCredential, sealed};

use crate::{
    Error,
    billing::policy::{Caller, Candidate},
    cache::{Cache, CasOutcome, Replacement},
    client::Client,
    config::{Manager, McpServer, Snapshot},
    engine::{Capture, execution::Entrance},
    management::ManagementError,
    standard::Credentials,
    transport::{Body, Request, Response},
};
use bytes::Bytes;
use futures_util::future::join_all;
use gyrcora_mcp::{
    client::{self, Answer, CallError, Mode, Target},
    server::{self, Inbound},
    tool,
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::IpAddr, sync::Arc, time::Duration};

/// Why a server cannot have this address.
pub fn check_url(url: &str) -> Result<(), &'static str> {
    crate::config::server_url(url).map(drop)
}

/// The channel name of servers in access rules.
pub const CHANNEL: &str = "mcp";

const TOOLS_TTL: Duration = Duration::from_secs(300);
/// Without a request the next one opens a new session.
const SESSION_TTL: Duration = Duration::from_secs(86_400);
/// One slow server must not hold back the tools of the others.
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PAGES: usize = 50;
const LIST: &str = "tools/list";

pub struct Mcp {
    manager: Manager,
    credentials: Credentials,
    sign_ins: sign_in::Pending,
}

pub struct McpRequest {
    /// One server under its own tool names. Otherwise all, with the server ID
    /// in front of each tool name.
    pub server: Option<String>,
    /// Limits which servers a request to all of them covers.
    pub servers: Option<Vec<String>>,
    pub client_ip: Option<IpAddr>,
    pub request: Request<Bytes>,
}

/// Reaches the caller, so it never quotes what a server said.
struct Failure(String);

type Served<T> = Result<T, Failure>;

fn failure(server: &McpServer, error: impl std::fmt::Display) -> Failure {
    Failure(format!("MCP server {}: {error}", server.id))
}

/// The session a caller has with one server, for all instances.
#[derive(Serialize, Deserialize)]
struct Binding {
    credential: String,
    mode: Mode,
}

struct Connection {
    credential: String,
    version: i64,
    headers: HeaderMap,
    mode: Mode,
}

struct Server<'a> {
    config: &'a McpServer,
    client: Arc<Client>,
    /// Usable by the caller, preferred one first.
    credentials: Vec<&'a str>,
}

impl Server<'_> {
    fn nature(&self, tool: &Tool) -> Nature {
        let own = self.config.tools.get(tool.name());
        own.copied().unwrap_or_else(|| tool.declared())
    }

    fn target<'a>(&'a self, headers: &'a HeaderMap) -> Target<'a> {
        Target {
            client: &*self.client,
            address: &self.config.url,
            headers,
        }
    }

    fn key(&self, kind: &str, rest: &str) -> String {
        let scope = format!("{}\n{}\n{rest}", self.config.id, self.config.url);
        format!("mcp-{kind}:{}", blake3::hash(scope.as_bytes()).to_hex())
    }
}

fn permitted(caller: &Caller<'_>, server: &str, tool: &str, nature: Nature) -> bool {
    let candidate = Candidate {
        provider: server,
        channel: CHANNEL,
        upstream_model: Some(tool),
    };
    caller
        .request(nature.operation(), None)
        .is_ok_and(|request| request.authorize(candidate).is_ok())
}

impl Mcp {
    pub fn new(manager: Manager, credentials: Credentials) -> Self {
        Self {
            manager,
            credentials,
            sign_ins: Default::default(),
        }
    }

    async fn client(snapshot: &Snapshot, server: &McpServer) -> Served<Arc<Client>> {
        let network = &snapshot.network;
        let config = network
            .connection(&Default::default(), None, server.network.as_ref())
            .map_err(|_| failure(server, "unknown client"))?;
        let client = network.clients.get(&config).await;
        client.map_err(|_| failure(server, "no HTTP client"))
    }

    /// The credentials that are stored, enabled and not refused for good.
    async fn usable<'a>(
        &self,
        snapshot: &Snapshot,
        server: &'a McpServer,
        visible: impl Fn(&str) -> bool,
    ) -> Result<Vec<&'a str>, Error> {
        let mut ids: Vec<&str> = server
            .credentials
            .iter()
            .map(|credential| credential.id.as_str())
            .filter(|id| visible(id))
            .filter(|id| !snapshot.accounting.credential_policy(id).disabled)
            .collect();
        let supply = self
            .manager
            .store()
            .supply(&ids)
            .await
            .map_err(|_| Error::Unavailable)?;
        ids.retain(|id| {
            let state = supply.credentials.get(*id);
            state.is_some_and(|state| state.invalid.is_none())
        });
        Ok(ids)
    }

    async fn servers<'a>(
        &self,
        snapshot: &'a Snapshot,
        caller: &Caller<'_>,
        request: &McpRequest,
    ) -> Result<Vec<Server<'a>>, Error> {
        if !Nature::ALL
            .iter()
            .any(|nature| caller.request(nature.operation(), None).is_ok())
        {
            return Err(Error::Forbidden);
        }
        let mut found = Vec::new();
        for config in &snapshot.document.mcp_servers {
            let asked = match (&request.server, &request.servers) {
                (Some(id), _) => *id == config.id,
                (None, Some(ids)) => ids.contains(&config.id),
                (None, None) => true,
            };
            if !asked || !config.enabled || !caller.can_use_provider(&config.id) {
                continue;
            }
            let visible = |id: &str| caller.can_use_credential(id);
            let credentials = self.usable(snapshot, config, visible).await?;
            if credentials.is_empty() {
                continue;
            }
            let client = match Self::client(snapshot, config).await {
                Ok(client) => client,
                Err(Failure(reason)) => {
                    tracing::warn!(reason, "MCP server left out");
                    continue;
                }
            };
            found.push(Server {
                config,
                client,
                credentials,
            });
        }
        if request.server.is_some() && found.is_empty() {
            return Err(Error::Resource(crate::resource::Error::NotFound));
        }
        Ok(found)
    }

    pub async fn serve(&self, entrance: &Entrance, request: McpRequest) -> Result<Reply, Error> {
        let snapshot = self.manager.snapshot();
        let verified = entrance.verify(self.manager.store()).await?;
        let caller = snapshot
            .accounting
            .caller(&verified.caller, verified.grant.as_ref())
            .map_err(Error::Accounting)?;
        let head = &request.request;
        let session = Session {
            mcp: self,
            snapshot: &snapshot,
            caller: &caller,
            id: format!(
                "{}\n{}",
                caller.identity().namespace(),
                server::session(&head.headers).unwrap_or_default()
            ),
        };
        let servers = self.servers(&snapshot, &caller, &request).await?;
        if head.method == Method::DELETE {
            join_all(servers.iter().map(|server| session.end(server))).await;
            return Ok(Reply::empty(StatusCode::NO_CONTENT));
        }
        if head.method != Method::POST {
            // The gateway sends nothing that was not asked for.
            let mut reply = Reply::empty(StatusCode::METHOD_NOT_ALLOWED);
            let allow = HeaderValue::from_static("POST, DELETE");
            reply.headers.insert(header::ALLOW, allow);
            return Ok(reply);
        }
        let mut message = match server::read(&head.headers, &head.body) {
            Ok(message) => message,
            Err(reply) => return Ok(*reply),
        };
        let inbound = std::mem::replace(&mut message.inbound, Inbound::Notification);
        Ok(match inbound {
            Inbound::Initialize(version) => {
                let id = sign_in::random().map_err(|_| Error::Unavailable)?;
                message.initialize(version).with_session(&id)
            }
            Inbound::Discover => message.discover(),
            Inbound::Ping => message.pong(),
            Inbound::Notification => Reply::empty(StatusCode::ACCEPTED),
            Inbound::Unknown(method) => message.unknown_method(&method),
            Inbound::ListTools => {
                let prefixed = request.server.is_none();
                let listed = join_all(servers.iter().map(|s| session.offered(s, prefixed)));
                let mut tools = Vec::new();
                for result in listed.await {
                    match result {
                        Ok(offered) => tools.extend(offered),
                        Err(Failure(reason)) if prefixed => {
                            tracing::warn!(reason, "MCP server left out of the tool list");
                        }
                        Err(Failure(reason)) => {
                            return Ok(Reply::bad_gateway(&message.id, &reason));
                        }
                    }
                }
                message.tools(tools)
            }
            Inbound::CallTool { name, params } => {
                session
                    .call(&servers, &request, &message, &name, params)
                    .await
            }
        })
    }

    /// The tools as the server lists them now, for the operator. The server
    /// may be unpublished.
    pub async fn tools(
        &self,
        server: &McpServer,
        credential: Option<&str>,
    ) -> Result<Vec<Tool>, ManagementError> {
        let refused = |Failure(reason)| ManagementError::InvalidField {
            field: "server".into(),
            reason,
        };
        crate::config::server_url(&server.url).map_err(|e| refused(failure(server, e)))?;
        let snapshot = self.manager.snapshot();
        let chosen = |id: &str| credential.is_none_or(|chosen| chosen == id);
        let credentials = self
            .usable(&snapshot, server, chosen)
            .await
            .map_err(|_| ManagementError::Unavailable)?;
        let Some(&id) = credentials.first() else {
            return Err(refused(failure(server, "no usable credential")));
        };
        let server = Server {
            config: server,
            client: Self::client(&snapshot, server).await.map_err(refused)?,
            credentials,
        };
        let listing = async {
            let connection = self.open(&server, id).await?;
            let mut tools = Vec::new();
            let mut params = Some(json!({}));
            for _ in 0..MAX_PAGES {
                let Some(asked) = params.take() else { break };
                let target = server.target(&connection.headers);
                let answer = client::request(target, &connection.mode, None, LIST, asked).await;
                let answer = answer.map_err(|error| failure(server.config, error))?;
                params = page(&server, answer, &mut tools)?;
            }
            client::close(server.target(&connection.headers), &connection.mode).await;
            Ok(tools)
        };
        tokio::time::timeout(LIST_TIMEOUT, listing)
            .await
            .unwrap_or_else(|_| Err(failure(server.config, "no answer in time")))
            .map_err(refused)
    }

    /// Opens a session, renewing a refused credential once.
    async fn open(&self, server: &Server<'_>, id: &str) -> Served<Connection> {
        let mut refused = None;
        loop {
            let (headers, version) = self.headers(server, id, refused).await?;
            match client::open(server.target(&headers)).await {
                Ok(mode) => {
                    return Ok(Connection {
                        credential: id.to_owned(),
                        version,
                        headers,
                        mode,
                    });
                }
                Err(CallError::Unauthorized) if refused.is_none() => refused = Some(version),
                Err(error) => return Err(failure(server.config, error)),
            }
        }
    }
}

/// Adds a page of the tool list and returns what to ask for next.
fn page(server: &Server<'_>, answer: Answer, tools: &mut Vec<Tool>) -> Served<Option<Value>> {
    let result = answer.map_err(|_| failure(server.config, "the server did not list its tools"))?;
    let (page, next) = client::tools_page(result).map_err(|error| failure(server.config, error))?;
    tools.extend(page);
    Ok(next.map(|cursor| json!({"cursor": cursor})))
}

/// One caller's session over the servers.
struct Session<'a> {
    mcp: &'a Mcp,
    snapshot: &'a Snapshot,
    caller: &'a Caller<'a>,
    id: String,
}

impl Session<'_> {
    fn cache(&self) -> &dyn Cache {
        self.mcp.manager.cache()
    }

    async fn bounded<T>(
        &self,
        server: &Server<'_>,
        work: impl Future<Output = Served<T>>,
    ) -> Served<T> {
        let limit = self.snapshot.document.execution.deadline_secs.get();
        tokio::time::timeout(Duration::from_secs(limit.into()), work)
            .await
            .unwrap_or_else(|_| Err(failure(server.config, "no answer in time")))
    }

    async fn connect(&self, server: &Server<'_>) -> Served<Connection> {
        let key = server.key("session", &self.id);
        let storage = |_| failure(server.config, "session storage failed");
        // The second round reads the session of whoever stored one first.
        for _ in 0..2 {
            let entry = self.cache().get(&key).await.map_err(storage)?;
            let bound = entry
                .as_ref()
                .and_then(|entry| serde_json::from_slice::<Binding>(&entry.value).ok())
                .filter(|binding| server.credentials.contains(&binding.credential.as_str()));
            if let Some(Binding { credential, mode }) = bound {
                let (headers, version) = self.mcp.headers(server, &credential, None).await?;
                return Ok(Connection {
                    credential,
                    version,
                    headers,
                    mode,
                });
            }
            let connection = self.mcp.open(server, server.credentials[0]).await?;
            let binding = Binding {
                credential: connection.credential.clone(),
                mode: connection.mode.clone(),
            };
            let replacement = Replacement {
                value: serde_json::to_vec(&binding)
                    .map_err(|_| failure(server.config, "session storage failed"))?,
                ttl: SESSION_TTL,
            };
            let version = entry.map(|entry| entry.version);
            let stored = self
                .cache()
                .compare_exchange(&key, version, Some(replacement))
                .await
                .map_err(storage)?;
            if stored != CasOutcome::Conflict {
                return Ok(connection);
            }
            client::close(server.target(&connection.headers), &connection.mode).await;
        }
        Err(failure(server.config, "the session could not be opened"))
    }

    /// Renews a refused credential and reopens an ended session, each once.
    async fn request(
        &self,
        server: &Server<'_>,
        connection: &mut Connection,
        capabilities: Option<&Value>,
        method: &str,
        params: Value,
    ) -> Served<Answer> {
        let (mut renewed, mut reopened) = (false, false);
        loop {
            let target = server.target(&connection.headers);
            let sent = client::request(
                target,
                &connection.mode,
                capabilities,
                method,
                params.clone(),
            );
            match sent.await {
                Ok(answer) => return Ok(answer),
                Err(CallError::Unauthorized) if !renewed => {
                    renewed = true;
                    let refused = Some(connection.version);
                    let id = &connection.credential;
                    let (headers, version) = self.mcp.headers(server, id, refused).await?;
                    connection.headers = headers;
                    connection.version = version;
                }
                Err(CallError::SessionExpired) if !reopened => {
                    reopened = true;
                    let key = server.key("session", &self.id);
                    let _ = self.cache().delete(&key).await;
                    *connection = self.connect(server).await?;
                }
                Err(error) => return Err(failure(server.config, error)),
            }
        }
    }

    async fn tools(&self, server: &Server<'_>, connection: &mut Connection) -> Served<Vec<Tool>> {
        let key = server.key("tools", &connection.credential);
        if let Ok(Some(entry)) = self.cache().get(&key).await
            && let Ok(tools) = serde_json::from_slice(&entry.value)
        {
            return Ok(tools);
        }
        let mut tools = Vec::new();
        let mut params = Some(json!({}));
        for _ in 0..MAX_PAGES {
            let Some(asked) = params.take() else { break };
            let answer = self.request(server, connection, None, LIST, asked).await?;
            params = page(server, answer, &mut tools)?;
        }
        if let Ok(value) = serde_json::to_vec(&tools)
            && let Err(error) = self.cache().put(&key, value, TOOLS_TTL).await
        {
            tracing::warn!(%error, "MCP tool list not cached");
        }
        Ok(tools)
    }

    async fn offered(&self, server: &Server<'_>, prefixed: bool) -> Served<Vec<Value>> {
        let listing = async {
            let mut connection = self.connect(server).await?;
            self.tools(server, &mut connection).await
        };
        let tools = tokio::time::timeout(LIST_TIMEOUT, listing)
            .await
            .unwrap_or_else(|_| Err(failure(server.config, "no answer in time")))?;
        let id = &server.config.id;
        let offered = tools.into_iter().filter_map(|tool| {
            let nature = server.nature(&tool);
            if !permitted(self.caller, id, tool.name(), nature) {
                return None;
            }
            let name = if prefixed {
                tool::exposed_name(id, tool.name())?
            } else {
                tool.name().to_owned()
            };
            Some(tool.offered(name, nature))
        });
        Ok(offered.collect())
    }

    async fn call(
        &self,
        servers: &[Server<'_>],
        request: &McpRequest,
        message: &server::Request,
        name: &str,
        mut params: Value,
    ) -> Reply {
        let known = |id: &str| servers.iter().find(|server| server.config.id == id);
        let candidates: Vec<_> = if request.server.is_some() {
            servers.iter().map(|server| (server, name)).collect()
        } else {
            let ids = servers.iter().map(|server| server.config.id.as_str());
            tool::resolve(name, ids)
                .filter_map(|(id, tool)| Some((known(id)?, tool)))
                .collect()
        };
        let started = web_time::SystemTime::now();
        let mut failed = None;
        for (server, tool) in candidates {
            let found = self.bounded(server, async {
                let mut connection = self.connect(server).await?;
                let tools = self.tools(server, &mut connection).await?;
                let nature = tools
                    .iter()
                    .find(|listed| listed.name() == tool)
                    .map(|listed| server.nature(listed))
                    .filter(|nature| permitted(self.caller, &server.config.id, tool, *nature));
                Ok((connection, nature))
            });
            let record = |credential, nature| {
                let runtime = &self.snapshot.runtime;
                let identity = self.caller.identity();
                let log = runtime.record_tool(identity, request.client_ip, started, |record| {
                    record.operation = nature;
                    record.provider = Some(server.config.id.clone());
                    record.model = Some(tool.to_owned());
                    record.credential_id = credential;
                })?;
                let head = &request.request;
                let mut seen = Request {
                    method: head.method.clone(),
                    path: head.path.clone(),
                    query: head.query.clone(),
                    headers: head.headers.clone(),
                    body: Body::Complete(head.body.clone()),
                };
                log.request("", &mut seen);
                Some(log)
            };
            let (mut connection, nature) = match found.await {
                Ok((_, None)) => continue,
                Ok((connection, Some(nature))) => (connection, nature),
                Err(Failure(reason)) => {
                    let reply = Reply::bad_gateway(&message.id, &reason);
                    finish(record(None, None), &reply);
                    failed = Some(reply);
                    continue;
                }
            };
            params["name"] = tool.into();
            let operation = Some(nature.operation().to_owned());
            let log = record(Some(connection.credential.clone()), operation);
            let capabilities = message.capabilities.as_ref();
            let answer = self.bounded(
                server,
                self.request(server, &mut connection, capabilities, "tools/call", params),
            );
            let reply = match answer.await {
                Ok(answer) => {
                    let refused = match &answer {
                        Ok(result) => result["isError"] == true,
                        Err(_) => true,
                    };
                    if let Some(log) = log.as_ref().filter(|_| refused) {
                        log.refused(&"the tool reported an error");
                    }
                    message.call(answer)
                }
                Err(Failure(reason)) => Reply::bad_gateway(&message.id, &reason),
            };
            finish(log, &reply);
            return reply;
        }
        failed.unwrap_or_else(|| Reply::unknown_tool(&message.id, name))
    }

    async fn end(&self, server: &Server<'_>) {
        let key = server.key("session", &self.id);
        let Ok(Some(entry)) = self.cache().get(&key).await else {
            return;
        };
        let _ = self.cache().delete(&key).await;
        if let Ok(binding) = serde_json::from_slice::<Binding>(&entry.value)
            && server.credentials.contains(&binding.credential.as_str())
            && let Ok((headers, _)) = self.mcp.headers(server, &binding.credential, None).await
        {
            let close = client::close(server.target(&headers), &binding.mode);
            let _ = tokio::time::timeout(LIST_TIMEOUT, close).await;
        }
    }
}

fn finish(log: Option<Capture>, reply: &Reply) {
    if let Some(log) = log {
        let body = reply.body.as_ref().map(Value::to_string);
        log.response(&mut Response {
            status: reply.status,
            headers: reply.headers.clone(),
            body: Body::Complete(body.unwrap_or_default().into()),
        });
    }
}
