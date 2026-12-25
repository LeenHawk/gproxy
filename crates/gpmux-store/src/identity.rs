//! Organizations, gateway API keys and the accounts that OAuth grants act for.
//!
//! Every call belongs to one [`Account`]: a user alone, or a user within one
//! organization. Keys and grants are bound to an account when they are issued
//! and never move. Leaving an organization permanently revokes the user's keys
//! and grants there. Disabling a user or an organization is reversible.
//!
//! Each request authenticates with one query and gets a [`Caller`]:
//!
//! | Entrance | Call |
//! | --- | --- |
//! | Host session | `Store::authenticate_session` with the selected account |
//! | API key | `Store::authenticate_key` |
//! | OAuth token | `Issuer::authenticate`, then `Store::authenticate_grant` |
//! | Next turn of a long connection | `Store::revalidate` |
//!
//! A grant without an account is rejected. Call `Store::bind_grant` with the
//! authorization code before redirecting, or with the user code after approving
//! a device. Clients that act on their own need `Store::set_client_account`.

mod access;
pub(crate) mod entity;
mod grant;
mod key;
mod organization;
mod users;

pub use access::Caller;
pub use entity::{
    binding::Model as GrantBinding, client_account::Model as ClientAccount,
    member::Model as Member, organization::Model as Organization,
};
pub use grant::GrantSource;
pub use key::{KEY_PREFIX, Key, KeyQuery, KeySettings};

use crate::database;
use sea_orm::{DatabaseTransaction, DeriveActiveEnum, EntityTrait, EnumIter, QuerySelect};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("not permitted")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("an organization needs at least one owner")]
    LastOwner,
    #[error("randomness unavailable")]
    Random,
    #[error(transparent)]
    Store(#[from] crate::Error),
}

/// Who a call belongs to and is charged to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Account {
    pub user_id: String,
    /// None for the personal account.
    pub organization_id: Option<String>,
}

/// Who performs a management operation. Only build `User` from a caller that
/// signed in interactively, never from one that presented a key or a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator<'a> {
    Platform,
    User(&'a str),
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, EnumIter, DeriveActiveEnum,
)]
#[serde(rename_all = "snake_case")]
#[sea_orm(rs_type = "String", db_type = "Text", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Role {
    Owner,
    Admin,
    /// May see the bills of the organization.
    Billing,
    Member,
}

impl Role {
    pub fn administers(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }

    /// Whether this role may assign or remove the other one.
    pub fn manages(self, other: Self) -> bool {
        self == Self::Owner || self == Self::Admin && !other.administers()
    }
}

pub(crate) const INDEXES: &str = "CREATE INDEX IF NOT EXISTS gpmux_api_keys_time
             ON gpmux_api_keys (created_at_ms, id);
         CREATE INDEX IF NOT EXISTS gpmux_api_keys_user
             ON gpmux_api_keys (user_id, created_at_ms, id);
         CREATE INDEX IF NOT EXISTS gpmux_api_keys_organization
             ON gpmux_api_keys (organization_id, created_at_ms, id);
         CREATE INDEX IF NOT EXISTS gpmux_grant_bindings_account
             ON gpmux_grant_bindings (user_id, organization_id);";

fn digest(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

/// Check that the account is usable, and keep its membership and the key until
/// the transaction ends, so that a concurrent removal revokes what it adds.
async fn hold(tx: &DatabaseTransaction, account: &Account, key_id: Option<&str>) -> Result<()> {
    if let Some(organization_id) = &account.organization_id {
        entity::member::Entity::find_by_id((organization_id.clone(), account.user_id.clone()))
            .lock_exclusive()
            .one(tx)
            .await
            .map_err(database)?;
    }
    access::session(tx, account)
        .await?
        .ok_or(Error::Forbidden)?;
    if let Some(id) = key_id {
        entity::key::Entity::find_by_id(id)
            .lock_exclusive()
            .one(tx)
            .await
            .map_err(database)?
            .filter(|key| {
                !key.revoked
                    && key.user_id == account.user_id
                    && key.organization_id == account.organization_id
            })
            .ok_or(Error::Forbidden)?;
    }
    Ok(())
}
