use crate::{Account, BoxFuture, ChannelError, HttpClient};
use serde_json::Value;

/// A credential that expires. The channel talks to the token endpoint; the
/// engine holds the lease, stores the result, and only then uses it.
pub trait Auth: Send + Sync {
    /// Whether to renew before sending. Must be false for a secret that cannot
    /// be renewed, such as an API key stored under an OAuth channel.
    fn due(&self, account: &Account<'_>, now_ms: i64) -> bool;

    fn renew<'a>(
        &'a self,
        account: Account<'a>,
        client: &'a dyn HttpClient,
    ) -> BoxFuture<'a, Result<Renewed, AuthError>>;

    /// `None`: credentials are pasted, not obtained by signing in.
    fn login(&self) -> Option<&dyn Login> {
        None
    }
}

/// Replaces the stored secret whole; it is never merged. No `Debug`.
pub struct Renewed {
    pub secret: Value,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// The grant is gone. `permanent: false` leaves the stored credential
    /// enabled, for a suspension that can be lifted.
    #[error("credential rejected: {reason}")]
    Rejected { reason: String, permanent: bool },
    /// Nothing was decided; the stored credential is still the current one.
    #[error(transparent)]
    Failed(#[from] ChannelError),
}

/// Browser and device sign-in as the same two steps. `state` is the channel's
/// own (PKCE verifier, device code); the host stores it between the steps and
/// never sends it to the browser.
pub trait Login: Send + Sync {
    fn start<'a>(
        &'a self,
        account: Account<'a>,
        client: &'a dyn HttpClient,
    ) -> BoxFuture<'a, Result<LoginStart, AuthError>>;

    /// `input` is what the user pasted or the callback delivered; `None` when
    /// polling a device login.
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
    /// Shown to the user in a device login.
    pub user_code: Option<String>,
    pub state: Value,
    pub expires_at_ms: i64,
}

pub enum LoginStep {
    Pending { retry_after_ms: u64 },
    Done(Renewed),
}
