//! What a host offers for managing its certificate.
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

/// Without this hook the host does not serve HTTPS.
pub trait Https: Send + Sync {
    fn state(&self) -> BoxFuture<'_, Result<HttpsState, String>>;
    /// Takes effect without a restart. An error says what is wrong with it.
    fn change(&self, change: HttpsChange) -> BoxFuture<'_, Result<(), String>>;
    /// Ask for a certificate now instead of after the usual delay.
    fn retry(&self);
}

/// The public port that Let's Encrypt connects to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum HttpsChallenge {
    /// 80
    Http,
    /// 443
    Tls,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum HttpsSettings {
    Off,
    /// From Let's Encrypt.
    Request {
        names: Vec<String>,
        challenge: HttpsChallenge,
        /// Whether there is a token.
        cloudflare: bool,
        staging: bool,
    },
    Upload,
    /// Files of the host.
    Files,
}

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum HttpsChange {
    Off,
    Request {
        names: Vec<String>,
        challenge: HttpsChallenge,
        /// None keeps the token, an empty one removes it.
        cloudflare_token: Option<String>,
        staging: bool,
    },
    /// PEM texts.
    Upload {
        chain: String,
        key: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HttpsCertificate {
    pub names: Vec<String>,
    pub issuer: String,
    pub not_before_ms: i64,
    pub not_after_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HttpsState {
    /// The configuration of the host decides, so nothing can be changed here.
    pub fixed: bool,
    /// Where the gateway listens.
    pub port: u16,
    /// Where it listens for the `http` challenge.
    pub http_port: u16,
    /// The host has a command for DNS records.
    pub dns_command: bool,
    pub settings: HttpsSettings,
    /// The one in use.
    pub certificate: Option<HttpsCertificate>,
    pub requesting: bool,
    pub error: Option<String>,
    pub retry_at_ms: Option<i64>,
}
