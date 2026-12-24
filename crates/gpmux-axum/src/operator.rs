//! The single administrator that the host authorized at startup.
//! See `operator.md` for the routes and the security boundary.
mod routes;

use crate::{AccessError, Authenticate, Management, contract::routes};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gpmux::{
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
const MAX_SESSIONS: usize = 32;

type TokenDigest = [u8; 32];

#[derive(Clone)]
pub struct Operator {
    manager: Manager,
    credentials: Credentials,
    channels: Option<Arc<Channels>>,
    logins: Arc<Mutex<HashMap<String, routes::channels::Pending>>>,
    logs: Option<LogStore>,
    user_id: Arc<str>,
    bootstrap: Option<TokenDigest>,
    /// Expiry by token digest. Sessions end with the process.
    sessions: Arc<Mutex<HashMap<TokenDigest, Instant>>>,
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
        Self {
            manager,
            credentials,
            channels: None,
            logins: Default::default(),
            logs: None,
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

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// The account, configuration and operator routes.
    pub fn management(&self) -> Management {
        let configured = Management::configured(self.clone());
        let operations = crate::authenticated(routes::routes(self.clone()), Scoped(self.clone()));
        let login = login_routes().with_state(self.clone());
        Management(configured.0.merge(operations).merge(login))
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<TokenDigest, Instant>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_bootstrap(&self, token: &TokenDigest) -> bool {
        self.bootstrap
            .is_some_and(|expected| expected.ct_eq(token).into())
    }

    /// Accepts the bootstrap token or an unexpired session token.
    fn verify(&self, headers: &HeaderMap) -> Result<(), AccessError> {
        let token = digest(bearer(headers)?);
        let session = self
            .sessions()
            .get(&token)
            .is_some_and(|expiry| *expiry > Instant::now());
        (session || self.is_bootstrap(&token))
            .then_some(())
            .ok_or(AccessError::Unauthenticated)
    }

    fn sign_in(&self) -> SignIn {
        self.manager.sign_in(self.user_id.to_string())
    }

    /// The operator's personal account, which must still be enabled.
    async fn select(&self) -> Result<Session, AccessError> {
        match self.sign_in().select(None).await {
            Ok(session) => Ok(session),
            Err(ManagementError::Forbidden) => Err(AccessError::Forbidden),
            Err(_) => Err(AccessError::Unavailable),
        }
    }
}

impl Authenticate for Operator {
    type Session = SignIn;

    async fn authenticate(&self, headers: &HeaderMap) -> Result<SignIn, AccessError> {
        self.verify(headers)?;
        self.select().await?;
        Ok(self.sign_in())
    }
}

/// Operator routes receive the selected account, so it is looked up once.
struct Scoped(Operator);

impl Authenticate for Scoped {
    type Session = Session;

    async fn authenticate(&self, headers: &HeaderMap) -> Result<Session, AccessError> {
        self.0.verify(headers)?;
        self.0.select().await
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
}

/// Only the bootstrap token opens a session, so a session cannot extend itself.
async fn login(
    State(operator): State<Operator>,
    headers: HeaderMap,
) -> Result<([(header::HeaderName, &'static str); 1], Json<Login>), StatusCode> {
    let presented = digest(bearer(&headers).map_err(status)?);
    if !operator.is_bootstrap(&presented) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    operator.select().await.map_err(status)?;
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let token = URL_SAFE_NO_PAD.encode(secret);
    let now = Instant::now();
    {
        let mut sessions = operator.sessions();
        sessions.retain(|_, expiry| *expiry > now);
        if sessions.len() >= MAX_SESSIONS {
            let oldest = sessions.iter().min_by_key(|(_, expiry)| **expiry);
            if let Some(oldest) = oldest.map(|(key, _)| *key) {
                sessions.remove(&oldest);
            }
        }
        sessions.insert(digest(&token), now + SESSION_TTL);
    }
    let expires = SystemTime::now() + SESSION_TTL;
    let expires_at_ms = expires
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let body = Json(Login {
        token,
        expires_at_ms,
    });
    Ok(([(header::CACHE_CONTROL, "no-store")], body))
}
