//! Bound memory use and keep Argon2 off the async executor.
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::http::StatusCode;
use gproxy::store::Store;
use tokio::sync::Semaphore;

static WORKERS: Semaphore = Semaphore::const_new(2);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "NewPassword"))]
pub(super) struct Password {
    pub password: String,
}

async fn work<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, StatusCode> + Send + 'static,
) -> Result<T, StatusCode> {
    let permit = WORKERS
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        job()
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

pub(super) async fn hash(password: String) -> Result<String, StatusCode> {
    if password.trim().is_empty() || !(8..=1024).contains(&password.chars().count()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    digest(password).await
}

async fn digest(password: String) -> Result<String, StatusCode> {
    work(move || {
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        Argon2::default()
            .hash_password_with_salt(password.as_bytes(), &salt)
            .map(|hash: PasswordHash| hash.to_string())
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    })
    .await
}

pub(super) async fn verify(
    password: String,
    account: Option<(String, String)>,
) -> Result<String, StatusCode> {
    if password.len() > 4096 {
        return Err(StatusCode::UNAUTHORIZED);
    }
    work(move || {
        let Some((id, phc)) = account else {
            // Unknown and disabled users incur the same work as a failed login.
            let _: Result<PasswordHash, _> =
                Argon2::default().hash_password_with_salt(password.as_bytes(), &[0; 16]);
            return Err(StatusCode::UNAUTHORIZED);
        };
        let hash = PasswordHash::new(&phc).map_err(|_| StatusCode::UNAUTHORIZED)?;
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .map_err(|_| StatusCode::UNAUTHORIZED)?;
        Ok(id)
    })
    .await
}

/// Give the user with this name the password, or `administrator` both.
/// Changing the password signs the user out. The operator of the server may
/// choose a short one.
pub async fn set_password(
    store: &Store,
    administrator: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let failed = |error: gproxy::store::Error| error.to_string();
    let known = store.password_login(username).await.map_err(failed)?;
    if known.is_some() && verify(password.to_owned(), known.clone()).await.is_ok() {
        return Ok(());
    }
    if password.chars().count() > 1024 {
        return Err("use at most 1024 characters".into());
    }
    let hash = digest(password.to_owned())
        .await
        .map_err(|_| "cannot hash it")?;
    let id = match &known {
        Some((id, _)) => {
            let set = store.set_console_password(id, hash, false).await;
            set.map_err(failed)?;
            id
        }
        None => {
            store
                .import_console_identity(administrator, username.to_owned(), Some(hash))
                .await
                .map_err(failed)?;
            administrator
        }
    };
    store
        .end_sessions(id, None)
        .await
        .map_err(|e| e.to_string())
}
