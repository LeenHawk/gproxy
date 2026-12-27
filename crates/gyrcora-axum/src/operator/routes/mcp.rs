//! MCP servers before and after they are published. Secrets go in and never
//! come back.
use super::*;
use gyrcora::{
    config::McpServer,
    mcp::{Nature, SaveCredential, SignInStarted, StoredCredential, Tool},
};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    post "/admin/api/operator/mcp/tools" => tools;
    get "/admin/api/operator/mcp/credentials" => stored;
    post "/admin/api/operator/mcp/credentials" => save;
    post "/admin/api/operator/mcp/sign-in" => start;
    post "/admin/api/operator/mcp/sign-in/{session}" => finish;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ListMcpTools", optional_fields = nullable))]
struct List {
    server: McpServer,
    /// The first usable one if omitted.
    credential: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "McpTool"))]
struct ToolView {
    name: String,
    title: Option<String>,
    description: Option<String>,
    /// What the server says the tool does.
    declared: Nature,
}

impl From<Tool> for ToolView {
    fn from(tool: Tool) -> Self {
        Self {
            name: tool.name().to_owned(),
            title: tool.title().map(str::to_owned),
            description: tool.description().map(str::to_owned),
            declared: tool.declared(),
        }
    }
}

async fn tools(
    State(op): State<Operator>,
    user: User,
    request: Body<List>,
) -> Reply<Vec<ToolView>> {
    user.authorize(Action::ManageCredentials, None)?;
    let request = body(request)?;
    let credential = request.credential.as_deref();
    let tools = op.mcp.tools(&request.server, credential).await?;
    Ok(Json(tools.into_iter().map(ToolView::from).collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "McpCredentialsQuery"))]
struct Which {
    /// Separated by commas.
    ids: String,
}

async fn stored(
    State(op): State<Operator>,
    user: User,
    Query(which): Query<Which>,
) -> Reply<Vec<StoredCredential>> {
    user.authorize(Action::ManageCredentials, None)?;
    let ids: Vec<String> = which
        .ids
        .split(',')
        .filter(|id| !id.is_empty())
        .take(MAX_PAGE as usize)
        .map(str::to_owned)
        .collect();
    Ok(Json(op.mcp.stored(&ids).await?))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SavedMcpCredential"))]
struct Saved {
    id: String,
}

async fn save(
    State(op): State<Operator>,
    user: User,
    request: Body<SaveCredential>,
) -> Reply<Saved> {
    let request = body(request)?;
    user.authorize(Action::ManageCredentials, request.id.as_deref())?;
    let id = op.mcp.save(request).await?;
    crate::audit::object(&id);
    Ok(Json(Saved { id }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "StartMcpSignIn"))]
struct Start {
    server: McpServer,
}

async fn start(
    State(op): State<Operator>,
    user: User,
    request: Body<Start>,
) -> Reply<SignInStarted> {
    user.authorize(Action::ManageCredentials, None)?;
    let request = body(request)?;
    let started = op.mcp.start_sign_in(user.user_id(), &request.server);
    Ok(Json(started.await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "FinishMcpSignIn", optional_fields = nullable))]
struct Finish {
    /// The address on which the browser ended.
    address: String,
    /// Replaces this credential instead of creating one.
    credential: Option<String>,
}

async fn finish(
    State(op): State<Operator>,
    user: User,
    Path(session): Path<String>,
    request: Body<Finish>,
) -> Reply<Saved> {
    let request = body(request)?;
    user.authorize(Action::ManageCredentials, request.credential.as_deref())?;
    let id = op
        .mcp
        .finish_sign_in(
            user.user_id(),
            &session,
            &request.address,
            request.credential,
        )
        .await?;
    crate::audit::object(&id);
    Ok(Json(Saved { id }))
}
