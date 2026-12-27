//! Interactive password sessions and the local bootstrap administrator.
//! See `operator.md` for the routes and the security boundary.
mod issuers;
pub mod maintenance;
mod passwords;
mod routes;

use crate::{AccessError, Authenticate, Management, contract::routes};
use axum::{
    Json, Router,
    extract::State,
    extract::rejection::JsonRejection,
    http::{HeaderMap, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gyrcora::{
    config::Manager,
    management::{
        ManagementError,
        accounts::{Session, SignIn},
    },
    standard::{Channels, Credentials},
    store::LogStore,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

/// Shorter bootstrap tokens are refused.
const MIN_TOKEN: usize = 32;
const SESSION_TTL: Duration = Duration::from_secs(8 * 60 * 60);
const MAX_SESSIONS: usize = 1024;

struct ActiveSession {
    expires: Instant,
    user_id: String,
}

type TokenDigest = [u8; 32];

#[derive(Clone)]
pub struct Operator {
    manager: Manager,
    credentials: Credentials,
    channels: Option<Arc<Channels>>,
    logins: Arc<Mutex<HashMap<String, routes::channels::Pending>>>,
    mcp: Arc<gyrcora::mcp::Mcp>,
    logs: Option<LogStore>,
    issuer: Option<Arc<str>>,
    maintenance: Option<Arc<dyn maintenance::Maintenance>>,
    console: Option<Arc<crate::CustomConsole>>,
    public_url: Option<Arc<str>>,
    user_id: Arc<str>,
    bootstrap: Option<TokenDigest>,
    /// Expiry by token digest. Sessions end with the process.
    sessions: Arc<Mutex<HashMap<TokenDigest, ActiveSession>>>,
}

fn digest(token: &str) -> TokenDigest {
    Sha256::digest(token.as_bytes()).into()
}

/// Cookies are never read, so a browser cannot be made to act with ambient
/// authority. Cross-site requests are refused as well.
fn bearer(headers: &HeaderMap) -> Result<&str, AccessError> {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|site| site == "cross-site")
    {
        return Err(AccessError::Forbidden);
    }
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Err(AccessError::Unauthenticated);
    };
    value
        .to_str()
        .ok()
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("bearer") && !token.is_empty())
        .map(|(_, token)| token)
        .ok_or(AccessError::Unauthenticated)
}

impl Operator {
    /// `token` is a high-entropy secret generated outside the gateway. One
    /// shorter than 32 bytes disables administrator sign-in.
    pub fn new(manager: Manager, credentials: Credentials, user_id: String, token: String) -> Self {
        let bootstrap = (token.len() >= MIN_TOKEN).then(|| digest(&token));
        if bootstrap.is_none() {
            tracing::warn!("operator token is too short, administrator sign-in is disabled");
        }
        let mcp = gyrcora::mcp::Mcp::new(manager.clone(), credentials.clone());
        Self {
            mcp: Arc::new(mcp),
            manager,
            credentials,
            channels: None,
            logins: Default::default(),
            logs: None,
            issuer: None,
            maintenance: None,
            console: None,
            public_url: None,
            user_id: user_id.into(),
            bootstrap,
            sessions: Default::default(),
        }
    }

    pub fn with_channels(mut self, channels: Arc<Channels>) -> Self {
        self.channels = Some(channels);
        self
    }

    /// Serve the exchange logs. Without this the log routes return 503.
    pub fn with_logs(mut self, logs: LogStore) -> Self {
        self.logs = Some(logs);
        self
    }

    /// The installed OAuth issuer. Without it no client can be added.
    pub fn with_issuer(mut self, issuer: String) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    /// Updates and restarts by the host. Without it the console says that the
    /// host manages the version.
    pub fn with_maintenance(mut self, hook: Arc<dyn maintenance::Maintenance>) -> Self {
        self.maintenance = Some(hook);
        self
    }

    /// Without it no console can be uploaded.
    pub fn with_console(mut self, console: Arc<crate::CustomConsole>) -> Self {
        self.console = Some(console);
        self
    }

    /// Wins over the one in the configuration.
    pub fn with_public_url(mut self, url: Option<String>) -> Self {
        self.public_url = url.map(Into::into);
        self
    }

    /// The origin under which vendors reach this gateway. They only use HTTPS.
    pub(crate) fn public_url(&self) -> Option<String> {
        let stored = || self.manager.snapshot().document.instance.public_url.clone();
        let url = self
            .public_url
            .as_deref()
            .map(str::to_owned)
            .or_else(stored)?;
        let url = url.trim().trim_end_matches('/');
        let url = url.strip_suffix("/v1").unwrap_or(url);
        url.starts_with("https://").then(|| url.to_owned())
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    pub(crate) fn logs(&self) -> Option<&LogStore> {
        self.logs.as_ref()
    }

    pub(crate) fn settings(&self) -> gyrcora::config::ClientSettings {
        self.manager.snapshot().document.clients.clone()
    }

    pub(crate) fn store(&self) -> &gyrcora::store::Store {
        self.manager.store()
    }

    /// The account, configuration and operator routes.
    pub fn management(&self) -> Management {
        let configured = Management::configured(self.clone());
        let operations = crate::authenticated(routes::routes(self.clone()), Scoped(self.clone()));
        let login = login_routes().with_state(self.clone());
        let activity = crate::authenticated(
            crate::management::activity::routes().with_state(self.clone()),
            self.clone(),
        );
        let routes = configured.0.merge(operations).merge(login).merge(activity);
        Management(crate::audit::recorded(routes, self.clone()))
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<TokenDigest, ActiveSession>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_bootstrap(&self, token: &TokenDigest) -> bool {
        self.bootstrap
            .is_some_and(|expected| expected.ct_eq(token).into())
    }

    async fn verify(&self, headers: &HeaderMap) -> Result<SignIn, AccessError> {
        let secret = bearer(headers)?;
        let token = digest(secret);
        if let Some(id) = self.signed_in(&token) {
            return Ok(self.manager.sign_in(id));
        }
        let now_ms = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
        self.manager
            .key_sign_in(secret, now_ms)
            .await
            .map_err(|_| AccessError::Unavailable)?
            .ok_or(AccessError::Unauthenticated)
    }

    fn signed_in(&self, token: &TokenDigest) -> Option<String> {
        if self.is_bootstrap(token) {
            return Some(self.user_id.to_string());
        }
        self.sessions()
            .get(token)
            .filter(|session| session.expires > Instant::now())
            .map(|session| session.user_id.clone())
    }

    fn revoke(&self, user: &str) {
        self.sessions().retain(|_, session| session.user_id != user);
    }
}

async fn select(sign_in: &SignIn) -> Result<Session, AccessError> {
    match sign_in.select(None).await {
        Ok(session) => Ok(session),
        Err(ManagementError::Forbidden) => Err(AccessError::Forbidden),
        Err(_) => Err(AccessError::Unavailable),
    }
}

impl Authenticate for Operator {
    type Session = SignIn;

    async fn authenticate(&self, headers: &HeaderMap) -> Result<SignIn, AccessError> {
        self.verify(headers).await
    }
}

/// Operator routes receive the selected account, so it is looked up once.
struct Scoped(Operator);

impl Authenticate for Scoped {
    type Session = Session;

    async fn authenticate(&self, headers: &HeaderMap) -> Result<Session, AccessError> {
        select(&self.0.verify(headers).await?).await
    }
}

fn status(error: AccessError) -> StatusCode {
    match error {
        AccessError::Unauthenticated => StatusCode::UNAUTHORIZED,
        AccessError::Forbidden => StatusCode::FORBIDDEN,
        AccessError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    }
}

routes! {
    fn login_routes() -> Router<Operator>;
    post "/admin/api/operator/login" => login;
    get "/admin/api/operator/instance" => instance;
    get "/admin/api/operator/setup" => setup_required;
    post "/admin/api/operator/setup" => setup;
}

#[cfg(feature = "ts")]
pub(crate) fn describe_all(contract: &mut crate::contract::Contract) {
    describe(contract);
    routes::describe_all(contract);
}

#[derive(serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "Session"))]
struct Login {
    token: String,
    expires_at_ms: u64,
    user_id: String,
    administrator: bool,
}

type SessionReply = Result<([(header::HeaderName, &'static str); 1], Json<Login>), StatusCode>;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct SignInPassword {
    username: String,
    password: String,
}

async fn login(
    State(operator): State<Operator>,
    headers: HeaderMap,
    input: Result<Json<SignInPassword>, JsonRejection>,
) -> SessionReply {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let Json(form) = input.map_err(|_| StatusCode::BAD_REQUEST)?;
    let login = operator
        .manager
        .store()
        .password_login(form.username.trim())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if let Some((id, _)) = &login {
        crate::audit::object(id);
    }
    let id = passwords::verify(form.password, login).await?;
    crate::audit::user(&id);
    issue(operator, id).await
}

/// Shown before the sign-in, so it holds nothing else.
async fn instance(State(operator): State<Operator>) -> Json<gyrcora::config::InstanceSettings> {
    Json(operator.manager.snapshot().document.instance.clone())
}

async fn setup_required(State(operator): State<Operator>) -> Result<Json<bool>, StatusCode> {
    let pending = operator
        .manager
        .store()
        .needs_password(operator.user_id())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(pending && operator.bootstrap.is_some()))
}

/// Only the bootstrap key can set the first administrator password.
async fn setup(
    State(operator): State<Operator>,
    headers: HeaderMap,
    input: Result<Json<passwords::Password>, JsonRejection>,
) -> SessionReply {
    if !operator.is_bootstrap(&digest(bearer(&headers).map_err(status)?)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let Json(form) = input.map_err(|_| StatusCode::BAD_REQUEST)?;
    let hash = passwords::hash(form.password).await?;
    let id = operator.user_id().to_owned();
    if !operator
        .manager
        .store()
        .set_console_password(&id, hash, true)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::CONFLICT);
    }
    issue(operator, id).await
}

async fn issue(operator: Operator, user_id: String) -> SessionReply {
    let session = select(&operator.manager.sign_in(user_id.clone()))
        .await
        .map_err(status)?;
    let administrator = session
        .authorize(
            gyrcora::billing::policy::ManagementAction::ViewConfiguration,
            None,
        )
        .is_ok();
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let token = URL_SAFE_NO_PAD.encode(secret);
    let now = Instant::now();
    {
        let mut sessions = operator.sessions();
        sessions.retain(|_, session| session.expires > now);
        if sessions.len() >= MAX_SESSIONS {
            let oldest = sessions.iter().min_by_key(|(_, session)| session.expires);
            if let Some(oldest) = oldest.map(|(key, _)| *key) {
                sessions.remove(&oldest);
            }
        }
        sessions.insert(
            digest(&token),
            ActiveSession {
                expires: now + SESSION_TTL,
                user_id: user_id.clone(),
            },
        );
    }
    let expires = SystemTime::now() + SESSION_TTL;
    let expires_at_ms = expires
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let body = Json(Login {
        token,
        expires_at_ms,
        user_id,
        administrator,
    });
    Ok(([(header::CACHE_CONTROL, "no-store")], body))
}
