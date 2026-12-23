use crate::{AuthorizationDenied, OAuthErrorBody};
use serde::{Deserialize, Serialize};

/// Invalid issuer setup, reported to the host at startup.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("the {0} URL must be HTTP(S) without credentials, query or fragment")]
    InvalidUrl(&'static str),
    #[error("lifetimes must be positive")]
    ZeroLifetime,
    #[error("invalid OpenID Connect signing key")]
    SigningKey(#[source] jsonwebtoken::errors::Error),
    #[error("OpenID Connect needs an asymmetric key")]
    SymmetricKey,
    #[error("a published key needs a unique key ID")]
    KeyId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssuerErrorCode {
    InvalidRequest,
    InvalidClient,
    InvalidGrant,
    UnauthorizedClient,
    AccessDenied,
    UnsupportedGrantType,
    UnsupportedResponseType,
    InvalidScope,
    InvalidTarget,
    InvalidRedirectUri,
    InvalidClientMetadata,
    ServerError,
    AuthorizationPending,
    SlowDown,
    ExpiredToken,
    InvalidToken,
    InsufficientScope,
    LoginRequired,
    ConsentRequired,
}

impl IssuerErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::InvalidClient => "invalid_client",
            Self::InvalidGrant => "invalid_grant",
            Self::UnauthorizedClient => "unauthorized_client",
            Self::AccessDenied => "access_denied",
            Self::UnsupportedGrantType => "unsupported_grant_type",
            Self::UnsupportedResponseType => "unsupported_response_type",
            Self::InvalidScope => "invalid_scope",
            Self::InvalidTarget => "invalid_target",
            Self::InvalidRedirectUri => "invalid_redirect_uri",
            Self::InvalidClientMetadata => "invalid_client_metadata",
            Self::ServerError => "server_error",
            Self::AuthorizationPending => "authorization_pending",
            Self::SlowDown => "slow_down",
            Self::ExpiredToken => "expired_token",
            Self::InvalidToken => "invalid_token",
            Self::InsufficientScope => "insufficient_scope",
            Self::LoginRequired => "login_required",
            Self::ConsentRequired => "consent_required",
        }
    }

    pub fn status_code(self) -> u16 {
        match self {
            Self::InvalidClient | Self::InvalidToken => 401,
            Self::AccessDenied | Self::InsufficientScope => 403,
            Self::ServerError => 500,
            _ => 400,
        }
    }
}

impl std::fmt::Display for IssuerErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{code}: {description}")]
pub struct IssuerError {
    pub code: IssuerErrorCode,
    pub description: String,
    /// Internal cause for the host's log, never part of the response.
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl IssuerError {
    pub fn new(code: IssuerErrorCode, description: impl Into<String>) -> Self {
        Self {
            code,
            description: description.into(),
            source: None,
        }
    }

    #[must_use]
    pub fn with_source(
        mut self,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn body(&self) -> OAuthErrorBody {
        OAuthErrorBody {
            error: self.code.as_str().to_owned(),
            error_description: self.description.clone(),
        }
    }

    pub fn status_code(&self) -> u16 {
        self.code.status_code()
    }
}

macro_rules! constructors {
    ($($name:ident => $code:ident,)*) => {
        impl IssuerError {
            $(
                pub fn $name(description: impl Into<String>) -> Self {
                    Self::new(IssuerErrorCode::$code, description)
                }
            )*
        }
    };
}

constructors! {
    invalid_request => InvalidRequest,
    invalid_client => InvalidClient,
    invalid_grant => InvalidGrant,
    unauthorized_client => UnauthorizedClient,
    access_denied => AccessDenied,
    unsupported_grant_type => UnsupportedGrantType,
    unsupported_response_type => UnsupportedResponseType,
    invalid_scope => InvalidScope,
    invalid_target => InvalidTarget,
    invalid_redirect_uri => InvalidRedirectUri,
    invalid_client_metadata => InvalidClientMetadata,
    server_error => ServerError,
    authorization_pending => AuthorizationPending,
    slow_down => SlowDown,
    expired_token => ExpiredToken,
    invalid_token => InvalidToken,
    insufficient_scope => InsufficientScope,
}

/// Why an authorization request failed, and where to report it.
#[derive(Debug, thiserror::Error)]
pub enum AuthorizeError {
    /// Show this on a page of the host. The redirect URI is unverified or the
    /// server failed.
    #[error(transparent)]
    Page(#[from] IssuerError),
    /// Redirect to the client's verified URI.
    #[error("{}: {}", .0.error, .0.error_description)]
    Redirect(AuthorizationDenied),
}
