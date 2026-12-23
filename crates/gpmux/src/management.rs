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
pub struct ListProviders {
    pub search: Option<String>,
    pub cursor: Option<String>,
    pub limit: std::num::NonZeroU32,
}

#[derive(Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub channel: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum ManagementError {
    Forbidden,
    NotFound,
    Conflict { reason: String },
    InvalidField { field: String, reason: String },
    Unavailable,
}
