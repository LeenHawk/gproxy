//! Sign-in to a server that names its own authorization server. Everything
//! but the server's address is discovered (RFC 9728, RFC 8414), registered
//! (RFC 7591) and bound to the server (RFC 8707).
use crate::{
    NAME,
    http::{self as wire, HttpError},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gyrcora_client::OutboundClient;
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use url::{Host, Url};

/// Nothing listens there. The operator copies the address on which the
/// browser ended.
const REDIRECT: &str = "http://127.0.0.1:47821/callback";
const LIMIT: usize = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the authorization server answered {0}")]
    Status(StatusCode),
    /// The grant or the client is gone for good.
    #[error("the authorization server refused: {0}")]
    Rejected(String),
    #[error(transparent)]
    Http(#[from] HttpError),
}

type Result<T> = std::result::Result<T, OAuthError>;

#[derive(Clone, Serialize, Deserialize)]
struct Registered {
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    token_endpoint: String,
    token_endpoint_auth_method: String,
}

/// The outcome of a sign-in with all that its renewal needs.
#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    /// None if the server did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_secs: Option<i64>,
    resource: String,
    client: Registered,
}

#[derive(Deserialize)]
struct Issued {
    access_token: String,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
}

pub struct SignIn {
    pub authorize_url: String,
    state: String,
    verifier: String,
    resource: String,
    client: Registered,
}

/// The host chooses unguessable values. `challenge` is the S256 digest of
/// `verifier` in base64url.
pub struct Proof {
    pub state: String,
    pub verifier: String,
    pub challenge: String,
}

#[derive(Deserialize)]
struct AuthorizationServer {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
    code_challenge_methods_supported: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
struct ResourceMetadata {
    resource: Option<String>,
    #[serde(default)]
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

/// Documents of the server choose these addresses.
fn safe(address: &str) -> Result<Url> {
    let url = Url::parse(address).map_err(|_| OAuthError::Invalid("invalid address"))?;
    let loopback = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if url.scheme() == "https" || (url.scheme() == "http" && loopback) {
        return Ok(url);
    }
    Err(OAuthError::Invalid("the sign-in needs HTTPS addresses"))
}

async fn send(
    client: &dyn OutboundClient,
    method: Method,
    address: &str,
    content_type: Option<&'static str>,
    authorization: Option<HeaderValue>,
    body: String,
) -> Result<(StatusCode, HeaderMap, Vec<u8>)> {
    safe(address)?;
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    if let Some(content_type) = content_type {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    }
    if let Some(value) = authorization {
        headers.insert(header::AUTHORIZATION, value);
    }
    let reply = wire::send(client, method, address, headers, body.into_bytes()).await?;
    let body = wire::whole(reply.body, LIMIT).await?;
    Ok((reply.status, reply.headers, body))
}

async fn document<T: DeserializeOwned>(
    client: &dyn OutboundClient,
    address: &str,
) -> Result<Option<T>> {
    let (status, _, body) = send(client, Method::GET, address, None, None, String::new()).await?;
    if !status.is_success() {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&body).ok())
}

/// One parameter of a `WWW-Authenticate: Bearer` challenge.
fn parameter(challenge: &str, name: &str) -> Option<String> {
    let mut rest = challenge.split_once(' ')?.1;
    loop {
        let (key, value) = rest.split_once('=')?;
        let value = value.trim_start();
        let (value, after) = match value.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"')?,
            None => value.split_once(',').unwrap_or((value, "")),
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.trim().to_owned()).filter(|value| !value.is_empty());
        }
        rest = after.trim_start_matches([',', ' ']);
    }
}

/// `/.well-known/{name}` in front of the path of the address, then the root.
fn well_known(url: &Url, name: &str) -> Vec<String> {
    let origin = url.origin().ascii_serialization();
    let path = url.path().trim_end_matches('/');
    let mut found = vec![format!("{origin}/.well-known/{name}{path}")];
    if !path.is_empty() {
        found.push(format!("{origin}/.well-known/{name}"));
    }
    found
}

fn covers(declared: &str, server: &Url) -> bool {
    Url::parse(declared).is_ok_and(|declared| {
        let path = declared.path().trim_end_matches('/');
        declared.origin() == server.origin()
            && server
                .path()
                .strip_prefix(path)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

async fn resource(client: &dyn OutboundClient, address: &str) -> Result<(ResourceMetadata, Url)> {
    let server = safe(address)?;
    let (status, headers, _) =
        send(client, Method::GET, address, None, None, String::new()).await?;
    let challenge = headers
        .get(header::WWW_AUTHENTICATE)
        .filter(|_| status == StatusCode::UNAUTHORIZED)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let mut addresses = well_known(&server, "oauth-protected-resource");
    if let Some(named) = parameter(challenge, "resource_metadata") {
        addresses.insert(0, named);
    }
    let mut metadata = ResourceMetadata::default();
    for address in addresses {
        if let Some(found) = document(client, &address).await? {
            metadata = found;
            break;
        }
    }
    if let Some(declared) = &metadata.resource
        && !covers(declared, &server)
    {
        return Err(OAuthError::Invalid(
            "the server's metadata describes another address",
        ));
    }
    if let Some(scope) = parameter(challenge, "scope") {
        metadata.scopes_supported = scope.split_whitespace().map(str::to_owned).collect();
    }
    Ok((metadata, server))
}

async fn authorization_server(
    client: &dyn OutboundClient,
    issuer: &str,
) -> Result<AuthorizationServer> {
    let url = safe(issuer)?;
    let mut addresses = well_known(&url, "oauth-authorization-server");
    addresses.truncate(1);
    addresses.extend(well_known(&url, "openid-configuration").into_iter().take(1));
    let path = url.path().trim_end_matches('/');
    if !path.is_empty() {
        let origin = url.origin().ascii_serialization();
        addresses.push(format!("{origin}{path}/.well-known/openid-configuration"));
    }
    for address in addresses {
        let Some(server) = document::<AuthorizationServer>(client, &address).await? else {
            continue;
        };
        if server.issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
            return Err(OAuthError::Invalid(
                "the authorization server's metadata names another issuer",
            ));
        }
        let methods = &server.code_challenge_methods_supported;
        if methods
            .as_ref()
            .is_some_and(|all| !all.iter().any(|method| method == "S256"))
        {
            return Err(OAuthError::Invalid(
                "the authorization server does not support PKCE with S256",
            ));
        }
        return Ok(server);
    }
    Err(OAuthError::Invalid(
        "the server offers no sign-in that can be discovered",
    ))
}

async fn register(client: &dyn OutboundClient, server: &AuthorizationServer) -> Result<Registered> {
    #[derive(Deserialize)]
    struct Registration {
        client_id: String,
        client_secret: Option<String>,
        token_endpoint_auth_method: Option<String>,
    }
    let address = server
        .registration_endpoint
        .as_deref()
        .ok_or(OAuthError::Invalid(
            "the authorization server does not register clients",
        ))?;
    let body = json!({
        "client_name": NAME,
        "redirect_uris": [REDIRECT],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    let json = Some("application/json");
    let (status, _, body) =
        send(client, Method::POST, address, json, None, body.to_string()).await?;
    if !status.is_success() {
        return Err(OAuthError::Status(status));
    }
    let found: Registration = serde_json::from_slice(&body)
        .map_err(|_| OAuthError::Invalid("invalid client registration"))?;
    let method = found.token_endpoint_auth_method.unwrap_or_else(|| {
        // The default of RFC 7591 for a client with a secret.
        let basic = found.client_secret.is_some();
        if basic { "client_secret_basic" } else { "none" }.to_owned()
    });
    Ok(Registered {
        client_id: found.client_id,
        client_secret: found.client_secret,
        token_endpoint: server.token_endpoint.clone(),
        token_endpoint_auth_method: method,
    })
}

impl SignIn {
    pub async fn start(client: &dyn OutboundClient, address: &str, proof: Proof) -> Result<Self> {
        let (metadata, server) = resource(client, address).await?;
        // Servers without metadata are their own authorization server.
        let issuer = metadata
            .authorization_servers
            .into_iter()
            .next()
            .unwrap_or_else(|| server.origin().ascii_serialization());
        let authorization = authorization_server(client, &issuer).await?;
        let registered = register(client, &authorization).await?;
        let resource = metadata.resource.unwrap_or_else(|| address.to_owned());
        let mut url = safe(&authorization.authorization_endpoint)?;
        let mut scopes = metadata.scopes_supported;
        let offline = "offline_access".to_owned();
        // Most servers issue no refresh token without it.
        if !scopes.is_empty()
            && authorization.scopes_supported.contains(&offline)
            && !scopes.contains(&offline)
        {
            scopes.push(offline);
        }
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("client_id", &registered.client_id)
                .append_pair("redirect_uri", REDIRECT)
                .append_pair("state", &proof.state)
                .append_pair("code_challenge", &proof.challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("resource", &resource);
            if !scopes.is_empty() {
                query.append_pair("scope", &scopes.join(" "));
            }
        }
        Ok(Self {
            authorize_url: url.into(),
            state: proof.state,
            verifier: proof.verifier,
            resource,
            client: registered,
        })
    }

    /// The code in the address on which the browser ended.
    pub fn code(&self, address: &str) -> Result<String> {
        let url = Url::parse(address.trim())
            .map_err(|_| OAuthError::Invalid("expected the full address"))?;
        let value = |name: &str| {
            let mut pairs = url.query_pairs();
            pairs
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if value("state").as_deref() != Some(&self.state) {
            return Err(OAuthError::Invalid("the address is from another sign-in"));
        }
        if value("error").is_some() {
            return Err(OAuthError::Invalid("the server denied the sign-in"));
        }
        value("code").ok_or(OAuthError::Invalid("the address carries no code"))
    }

    pub async fn finish(self, client: &dyn OutboundClient, code: &str) -> Result<Token> {
        let grant = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", REDIRECT),
            ("code_verifier", &self.verifier),
            ("resource", &self.resource),
        ];
        let issued = issue(client, &self.client, &grant).await?;
        Ok(Token {
            access_token: issued.access_token,
            refresh_token: issued.refresh_token,
            expires_in_secs: issued.expires_in,
            resource: self.resource,
            client: self.client,
        })
    }
}

impl Token {
    pub fn renewable(&self) -> bool {
        self.refresh_token.is_some()
    }

    pub async fn renew(&self, client: &dyn OutboundClient) -> Result<Self> {
        let refresh = self
            .refresh_token
            .as_deref()
            .ok_or(OAuthError::Invalid("the sign-in cannot be renewed"))?;
        let grant = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("resource", &self.resource),
        ];
        let issued = issue(client, &self.client, &grant).await?;
        Ok(Self {
            access_token: issued.access_token,
            // Without rotation the old one stays valid.
            refresh_token: issued.refresh_token.or_else(|| self.refresh_token.clone()),
            expires_in_secs: issued.expires_in,
            ..self.clone()
        })
    }
}

fn token_request(
    client: &Registered,
    grant: &[(&str, &str)],
) -> Result<(String, Option<HeaderValue>)> {
    let mut form = form_urlencoded::Serializer::new(String::new());
    form.extend_pairs(grant);
    let mut authorization = None;
    match (
        client.token_endpoint_auth_method.as_str(),
        &client.client_secret,
    ) {
        ("client_secret_basic", Some(secret)) => {
            let escape =
                |text: &str| form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
            let pair = format!("{}:{}", escape(&client.client_id), escape(secret));
            let value = format!("Basic {}", STANDARD.encode(pair));
            let mut value = HeaderValue::from_str(&value)
                .map_err(|_| OAuthError::Invalid("invalid client secret"))?;
            value.set_sensitive(true);
            authorization = Some(value);
        }
        (_, secret) => {
            form.append_pair("client_id", &client.client_id);
            if let Some(secret) = secret {
                form.append_pair("client_secret", secret);
            }
        }
    }
    Ok((form.finish(), authorization))
}

async fn issue(
    http: &dyn OutboundClient,
    client: &Registered,
    grant: &[(&str, &str)],
) -> Result<Issued> {
    let (body, authorization) = token_request(client, grant)?;
    let (status, _, body) = send(
        http,
        Method::POST,
        &client.token_endpoint,
        Some("application/x-www-form-urlencoded"),
        authorization,
        body,
    )
    .await?;
    if status.is_success() {
        return serde_json::from_slice::<Issued>(&body)
            .ok()
            .filter(|issued| !issued.access_token.is_empty())
            .ok_or(OAuthError::Invalid("invalid token response"));
    }
    let error = serde_json::from_slice::<Value>(&body).unwrap_or_default();
    match error["error"].as_str() {
        Some(code @ ("invalid_grant" | "invalid_client" | "unauthorized_client"))
            if matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED) =>
        {
            Err(OAuthError::Rejected(code.to_owned()))
        }
        _ => Err(OAuthError::Status(status)),
    }
}
