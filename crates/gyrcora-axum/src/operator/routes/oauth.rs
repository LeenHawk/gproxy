//! Applications that obtain tokens from this gateway. Changes apply to the
//! next request. A client secret is returned once and never listed.
use super::*;
use crate::oauth::{INFERENCE, MCP, MODELS_READ, check};
use axum::http::header;
use gyrcora::{
    oauth::{Client, GrantType, IssuerError, IssuerErrorCode, SecretMethod},
    store::RegisteredClient,
};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/oauth/clients" => list;
    post "/admin/api/operator/oauth/clients" => create;
    put "/admin/api/operator/oauth/clients/{id}" => update;
    delete "/admin/api/operator/oauth/clients/{id}" => remove;
    put "/admin/api/operator/oauth/clients/{id}/enabled" => enable;
    post "/admin/api/operator/oauth/clients/{id}/secret" => replace_secret;
    post "/admin/api/operator/oauth/clients/{id}/revoke" => revoke;
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OAuthFlow"))]
enum Flow {
    AuthorizationCode,
    DeviceCode,
    RefreshToken,
}

const FLOWS: [(Flow, GrantType); 3] = [
    (Flow::AuthorizationCode, GrantType::AuthorizationCode),
    (Flow::DeviceCode, GrantType::DeviceCode),
    (Flow::RefreshToken, GrantType::RefreshToken),
];

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OAuthScope"))]
enum Scope {
    #[serde(rename = "inference")]
    Inference,
    #[serde(rename = "models.read")]
    ModelsRead,
    #[serde(rename = "mcp")]
    Mcp,
}

const SCOPES: [(Scope, &str); 3] = [
    (Scope::Inference, INFERENCE),
    (Scope::ModelsRead, MODELS_READ),
    (Scope::Mcp, MCP),
];

/// How the client authenticates at the token endpoint. `none` is a public client.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OAuthClientAuth"))]
enum ClientAuth {
    None,
    ClientSecretBasic,
    ClientSecretPost,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OAuthClientSettings"))]
struct Settings {
    name: String,
    redirect_uris: Vec<String>,
    flows: Vec<Flow>,
    scopes: Vec<Scope>,
    /// Lets a confidential client look up any token of this gateway.
    introspection: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OAuthClient"))]
struct View {
    id: String,
    enabled: bool,
    auth: ClientAuth,
    settings: Settings,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "OAuthClients"))]
struct Listed {
    /// None if the public URL of this gateway cannot serve OAuth.
    issuer: Option<String>,
    clients: Vec<View>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CreateOAuthClient"))]
struct Create {
    /// Generated if omitted.
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    id: Option<String>,
    auth: ClientAuth,
    settings: Settings,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "IssuedOAuthClient"))]
struct Issued {
    id: String,
    /// Only for confidential clients. It cannot be read again.
    secret: Option<String>,
}

type Uncached = ([(header::HeaderName, &'static str); 1], Json<Issued>);

fn issued(id: String, secret: Option<String>) -> Uncached {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(Issued { id, secret }),
    )
}

impl From<RegisteredClient> for View {
    fn from(RegisteredClient { client, enabled }: RegisteredClient) -> Self {
        Self {
            enabled,
            auth: match client.secret.map(|secret| secret.method) {
                None => ClientAuth::None,
                Some(SecretMethod::ClientSecretBasic) => ClientAuth::ClientSecretBasic,
                Some(SecretMethod::ClientSecretPost) => ClientAuth::ClientSecretPost,
            },
            settings: Settings {
                name: client.name,
                redirect_uris: client.redirect_uris,
                flows: FLOWS
                    .iter()
                    .filter(|(_, grant)| client.grant_types.contains(grant))
                    .map(|(flow, _)| *flow)
                    .collect(),
                scopes: SCOPES
                    .iter()
                    .filter(|(_, name)| client.scopes.iter().any(|scope| scope == name))
                    .map(|(scope, _)| *scope)
                    .collect(),
                introspection: client.introspection.is_some(),
            },
            id: client.id,
        }
    }
}

fn failed(error: IssuerError) -> Failure {
    let field = match error.code {
        IssuerErrorCode::ServerError => {
            tracing::error!(?error, "OAuth client management failed");
            return ManagementError::Unavailable.into();
        }
        IssuerErrorCode::InvalidRedirectUri => "redirect_uris",
        _ => "settings",
    };
    invalid(field, &error.description)
}

/// HTTPS, HTTP on loopback, or the private scheme of a native application.
fn redirectable(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    match url.scheme() {
        "https" => url.has_host(),
        "http" => matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost")),
        "about" | "blob" | "data" | "file" | "ftp" | "javascript" | "vbscript" | "ws" | "wss" => {
            false
        }
        _ => true,
    }
}

impl Settings {
    /// Keeps the ID and the secret.
    fn apply(self, client: &mut Client) -> Result<(), IssuerError> {
        let metadata = |reason: &str| Err(IssuerError::invalid_client_metadata(reason));
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 128 {
            return metadata("the name must have 1 to 128 characters");
        }
        let code = self.flows.contains(&Flow::AuthorizationCode);
        let signs_in = code || self.flows.contains(&Flow::DeviceCode);
        if !signs_in && (!self.introspection || !self.flows.is_empty()) {
            return metadata("select authorization_code or device_code");
        }
        if signs_in && self.scopes.is_empty() {
            return metadata("select a scope");
        }
        if code && self.redirect_uris.is_empty()
            || !self.redirect_uris.iter().all(|u| redirectable(u))
        {
            return Err(IssuerError::invalid_redirect_uri(
                "expected HTTPS, HTTP on loopback or an application scheme",
            ));
        }
        client.name = name.to_owned();
        client.redirect_uris = self.redirect_uris;
        client.grant_types = FLOWS
            .iter()
            .filter(|(flow, _)| self.flows.contains(flow))
            .map(|(_, grant)| *grant)
            .collect();
        client.scopes = SCOPES
            .iter()
            .filter(|(scope, _)| self.scopes.contains(scope))
            .map(|(_, name)| (*name).to_owned())
            .collect();
        client.introspection = self
            .introspection
            .then(|| client.introspection.take().unwrap_or_default());
        check(client)
    }
}

async fn list(State(op): State<Operator>, user: User) -> Reply<Listed> {
    user.authorize(Action::ViewConfiguration, None)?;
    let clients = op.manager.store().clients().await?;
    Ok(Json(Listed {
        issuer: op.issuer.as_deref().map(str::to_owned),
        clients: clients.into_iter().map(View::from).collect(),
    }))
}

fn random_id() -> Result<String, Failure> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| ManagementError::Unavailable)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

async fn create(
    State(op): State<Operator>,
    user: User,
    request: Body<Create>,
) -> Result<Created<Uncached>, Failure> {
    user.authorize(Action::ManageConfiguration, None)?;
    if op.issuer.is_none() {
        return Err(ManagementError::Unavailable.into());
    }
    let request = body(request)?;
    let id = match request.id {
        Some(id) => id,
        None => random_id()?,
    };
    if id.is_empty()
        || id.len() > 128
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        || matches!(id.as_str(), "." | "..")
    {
        return Err(invalid("id", "use letters, digits, '-', '_' and '.'"));
    }
    crate::audit::object(&id);
    let mut client = Client {
        id,
        ..Default::default()
    };
    let method = match request.auth {
        ClientAuth::None => None,
        ClientAuth::ClientSecretBasic => Some(SecretMethod::ClientSecretBasic),
        ClientAuth::ClientSecretPost => Some(SecretMethod::ClientSecretPost),
    };
    let secret = method
        .map(|method| client.issue_secret_with(method))
        .transpose()
        .map_err(failed)?;
    request.settings.apply(&mut client).map_err(failed)?;
    if !op
        .manager
        .store()
        .add_client(&client)
        .await
        .map_err(failed)?
    {
        return Err(ManagementError::Conflict {
            reason: "the client ID is taken".into(),
        }
        .into());
    }
    Ok(Created(issued(client.id, secret)))
}

async fn update(
    State(op): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<Settings>,
) -> Reply<View> {
    user.authorize(Action::ManageConfiguration, None)?;
    let settings = body(request)?;
    let updated = op
        .manager
        .store()
        .update_client(&id, |client| settings.apply(client))
        .await
        .map_err(failed)?
        .ok_or(ManagementError::NotFound)?;
    Ok(Json(updated.into()))
}

async fn replace_secret(
    State(op): State<Operator>,
    user: User,
    Path(id): Path<String>,
) -> Result<Uncached, Failure> {
    user.authorize(Action::ManageConfiguration, None)?;
    let mut secret = None;
    op.manager
        .store()
        .update_client(&id, |client| {
            let Some(method) = client.secret.as_ref().map(|secret| secret.method) else {
                return Err(IssuerError::invalid_client_metadata(
                    "a public client has no secret",
                ));
            };
            secret = Some(client.issue_secret_with(method)?);
            Ok(())
        })
        .await
        .map_err(failed)?
        .ok_or(ManagementError::NotFound)?;
    Ok(issued(id, secret))
}

fn found(found: bool) -> Done {
    if !found {
        return Err(ManagementError::NotFound.into());
    }
    Ok(NoContent)
}

/// A disabled client is refused at once, and so are its tokens. Unexpired ones
/// work again after enabling it.
async fn enable(
    State(op): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<Enabled>,
) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let enabled = body(request)?.enabled;
    found(op.manager.store().set_client_enabled(&id, enabled).await?)
}

/// Ends every authorization of the client, which can ask for a new one.
async fn revoke(State(op): State<Operator>, user: User, Path(id): Path<String>) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    found(op.manager.store().revoke_client(&id).await?)
}

async fn remove(State(op): State<Operator>, user: User, Path(id): Path<String>) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    found(op.manager.store().delete_client(&id).await?)
}
