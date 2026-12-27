//! The Console and management SDK share these requests, responses, and errors. Hosts handle transport and serialization.
//! The provider list illustrates how to keep storage records and channel credentials out of the public API.
#[cfg(not(target_arch = "wasm32"))]
pub mod accounts;

use serde::{Deserialize, Serialize};
use std::future::Future;

pub trait Management {
    fn providers(
        &self,
        query: ListProviders,
    ) -> impl Future<Output = Result<Page<Provider>, ManagementError>> + Send;
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct ListProviders {
    pub search: Option<String>,
    pub cursor: Option<String>,
    pub limit: std::num::NonZeroU32,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ProviderSummary"))]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub channel: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ManagementError {
    Forbidden,
    NotFound,
    Conflict { reason: String },
    InvalidField { field: String, reason: String },
    Unavailable,
}

impl std::fmt::Display for ManagementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Forbidden => write!(f, "access denied"),
            Self::NotFound => write!(f, "resource not found"),
            Self::Conflict { reason } => write!(f, "conflict: {}", reason),
            Self::InvalidField { field, reason } => {
                write!(f, "invalid field '{}': {}", field, reason)
            }
            Self::Unavailable => write!(f, "service unavailable"),
        }
    }
}

impl std::error::Error for ManagementError {}
