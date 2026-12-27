//! Scope-bound identities, policy decisions and pricing for gyrcora.
#![forbid(unsafe_code)]
pub mod policy;
pub mod pricing;
pub mod quota;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "BillingIdentity"))]
pub struct Identity {
    pub user_id: String,
    pub organization_id: Option<String>,
    pub access: Access,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Access {
    Session,
    Key(String),
    Grant {
        id: String,
        client_id: String,
        key_id: Option<String>,
    },
}

impl Identity {
    pub fn key_id(&self) -> Option<&str> {
        match &self.access {
            Access::Key(id) => Some(id),
            Access::Grant { key_id, .. } => key_id.as_deref(),
            Access::Session => None,
        }
    }

    pub fn grant_id(&self) -> Option<&str> {
        match &self.access {
            Access::Grant { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Resource owner and continuation namespace. Use a structured key so
    /// delimiters inside externally assigned IDs cannot merge two tenants.
    pub fn namespace(&self) -> String {
        serde_json::to_string(self).expect("identity contains only strings")
    }
}
