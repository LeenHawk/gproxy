use crate::{Account, BoxFuture, ChannelError, HttpClient};
use serde_json::Value;

pub trait Auth: Send + Sync {
    fn due(&self, account: &Account<'_>, now_ms: i64) -> bool;

    fn renew<'a>(
        &'a self,
        account: Account<'a>,
        client: &'a dyn HttpClient,
    ) -> BoxFuture<'a, Result<Renewed, AuthError>>;

    fn login(&self) -> Option<&dyn Login> {
        None
    }
}

pub struct Renewed {
    pub secret: Value,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("credential rejected: {reason}")]
    Rejected { reason: String, permanent: bool },
    #[error(transparent)]
    Failed(#[from] ChannelError),
}

pub trait Login: Send + Sync {
    fn start<'a>(
        &'a self,
        account: Account<'a>,
        client: &'a dyn HttpClient,
    ) -> BoxFuture<'a, Result<LoginStart, AuthError>>;

    fn step<'a>(
        &'a self,
        account: Account<'a>,
        state: &'a Value,
        input: Option<&'a str>,
        client: &'a dyn HttpClient,
    ) -> BoxFuture<'a, Result<LoginStep, AuthError>>;
}

pub struct LoginStart {
    pub url: String,
    pub user_code: Option<String>,
    pub state: Value,
    pub expires_at_ms: i64,
}

pub enum LoginStep {
    Pending { retry_after_ms: u64 },
    Done(Renewed),
}
