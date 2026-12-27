use super::{
    Account, ClientAccount, Error, GrantBinding, Operator, Result, digest,
    entity::{binding, client_account},
    hold,
};
use crate::{
    Store, database,
    entity::{client, entry, revocation},
    insert_new,
};
use gyrcora_oauth::store::Kind;
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    QuerySelect, QueryTrait, Statement, Value, sea_query::OnConflict,
};
use serde::Serialize;
use std::collections::HashMap;

const PRUNE: &str = "
DELETE FROM gyrcora_grant_bindings
WHERE NOT EXISTS (
    SELECT 1 FROM gyrcora_oauth_entries e
    WHERE e.grant_id = gyrcora_grant_bindings.grant_id)";

/// Grants a client obtained on its own behalf.
const CLIENT_GRANTS: &str = "
SELECT DISTINCT grant_id FROM gyrcora_oauth_entries
WHERE client_id = $1 AND user_id IS NULL AND grant_id IS NOT NULL";

/// Names the grant to bind by what the issuer returned for it.
#[derive(Clone, Copy)]
pub enum GrantSource<'a> {
    /// An authorization code, or a token issued for a workload assertion.
    Secret(&'a str),
    /// The user code of an approved device.
    UserCode(&'a str),
}

/// An application that acts for a user.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Authorization {
    pub id: String,
    pub client_id: String,
    pub client_name: Option<String>,
    pub organization_id: Option<String>,
    pub key_id: Option<String>,
    pub scopes: Vec<String>,
    pub created_at_ms: Option<i64>,
    /// Without another refresh.
    pub expires_at_ms: i64,
}

impl Store {
    /// Bind a new grant to an account of its user, optionally limited like one
    /// of the keys of that account. Refreshed and exchanged tokens keep the
    /// binding. Repeating it is harmless, changing it is a conflict.
    pub async fn bind_grant(
        &self,
        source: GrantSource<'_>,
        account: &Account,
        key_id: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        let filter = match source {
            GrantSource::Secret(secret) => entry::Column::Digest.eq(digest(secret).to_vec()),
            GrantSource::UserCode(code) => {
                entry::Column::UserCode.eq(gyrcora_oauth::normalize_user_code(code))
            }
        };
        let tx = self.begin().await?;
        let entry = entry::Entity::find()
            .filter(filter)
            .one(&tx)
            .await
            .map_err(database)?
            .ok_or(Error::NotFound)?;
        let grant_id = entry.grant_id.ok_or(Error::NotFound)?;
        if entry.user_id.as_ref() != Some(&account.user_id) {
            return Err(Error::Forbidden);
        }
        hold(&tx, account, key_id).await?;
        let row = GrantBinding {
            grant_id,
            client_id: entry.client_id,
            user_id: account.user_id.clone(),
            organization_id: account.organization_id.clone(),
            key_id: key_id.map(str::to_owned),
            created_at_ms: Some(now_ms),
        };
        if !insert_new(&tx, row.clone()).await? {
            let bound = binding::Entity::find_by_id(row.grant_id.as_str())
                .one(&tx)
                .await
                .map_err(database)?
                .map(|bound| GrantBinding {
                    created_at_ms: row.created_at_ms,
                    ..bound
                });
            if bound != Some(row) {
                return Err(crate::Error::Conflict.into());
            }
        }
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    /// The applications a user authorized, newest first, as long as they hold
    /// a usable token.
    pub async fn authorizations(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> crate::Result<Vec<Authorization>> {
        let revoked = revocation::Entity::find()
            .select_only()
            .column(revocation::Column::GrantId)
            .into_query();
        let bindings = binding::Entity::find()
            .filter(binding::Column::UserId.eq(user_id))
            .filter(binding::Column::GrantId.not_in_subquery(revoked))
            .order_by_desc(binding::Column::CreatedAtMs)
            .order_by_asc(binding::Column::GrantId)
            .all(&self.db)
            .await
            .map_err(database)?;
        let bound = binding::Entity::find()
            .select_only()
            .column(binding::Column::GrantId)
            .filter(binding::Column::UserId.eq(user_id))
            .into_query();
        let entries = entry::Entity::find()
            .filter(entry::Column::GrantId.in_subquery(bound))
            .filter(entry::Column::Consumed.eq(false))
            .filter(entry::Column::ExpiresAtMs.gt(now_ms))
            .order_by_asc(entry::Column::ExpiresAtMs)
            .all(&self.db)
            .await
            .map_err(database)?;
        let names: HashMap<_, _> = self
            .clients()
            .await?
            .into_iter()
            .map(|registered| (registered.client.id, registered.client.name))
            .collect();
        // The entry that expires last decides.
        let mut live = HashMap::new();
        for entry in entries {
            if let Some(id) = entry.grant_id {
                live.insert(id, (entry.data, entry.expires_at_ms));
            }
        }
        let mut authorizations = Vec::new();
        for binding in bindings {
            let Some((data, expires_at_ms)) = live.remove(&binding.grant_id) else {
                continue;
            };
            let kind: Kind = serde_json::from_str(&data)?;
            authorizations.push(Authorization {
                client_name: names.get(&binding.client_id).cloned(),
                scopes: kind
                    .grant()
                    .map(|grant| grant.scopes.clone())
                    .unwrap_or_default(),
                id: binding.grant_id,
                client_id: binding.client_id,
                organization_id: binding.organization_id,
                key_id: binding.key_id,
                created_at_ms: binding.created_at_ms,
                expires_at_ms,
            });
        }
        Ok(authorizations)
    }

    /// Revoke a bound grant. Users can only revoke their own.
    /// Returns the ID of its client.
    pub async fn revoke_grant(&self, operator: Operator<'_>, grant_id: &str) -> Result<String> {
        let grant = binding::Entity::find_by_id(grant_id)
            .one(&self.db)
            .await
            .map_err(database)?
            .filter(|grant| match operator {
                Operator::Platform => true,
                Operator::User(user_id) => grant.user_id == user_id,
            })
            .ok_or(Error::NotFound)?;
        let row = revocation::Model {
            grant_id: grant_id.to_owned(),
        };
        insert_new(&self.db, row).await?;
        Ok(grant.client_id)
    }

    pub async fn client_account(&self, client_id: &str) -> crate::Result<Option<ClientAccount>> {
        client_account::Entity::find_by_id(client_id)
            .one(&self.db)
            .await
            .map_err(database)
    }

    /// Set who pays when a client acts without a user. A platform operation.
    /// The tokens the client already has for itself are revoked.
    pub async fn set_client_account(&self, row: ClientAccount) -> Result<()> {
        use client_account::Column;

        let account = Account {
            user_id: row.user_id.clone(),
            organization_id: row.organization_id.clone(),
        };
        let tx = self.begin().await?;
        client::Entity::find_by_id(row.client_id.as_str())
            .one(&tx)
            .await
            .map_err(database)?
            .ok_or(Error::NotFound)?;
        hold(&tx, &account, row.key_id.as_deref()).await?;
        revoke_grants(&tx, CLIENT_GRANTS, [row.client_id.as_str().into()]).await?;
        client_account::Entity::insert(row.into_active_model())
            .on_conflict(
                OnConflict::column(Column::ClientId)
                    .update_columns([Column::UserId, Column::OrganizationId, Column::KeyId])
                    .to_owned(),
            )
            .exec_without_returning(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    pub async fn remove_client_account(&self, client_id: &str) -> crate::Result<()> {
        let tx = self.begin().await?;
        client_account::Entity::delete_by_id(client_id)
            .exec(&tx)
            .await
            .map_err(database)?;
        revoke_grants(&tx, CLIENT_GRANTS, [client_id.into()]).await?;
        tx.commit().await.map_err(database)
    }

    /// Forget the bindings of grants that no longer exist. Call it after
    /// [`Store::prune_oauth`].
    pub async fn prune_grant_bindings(&self) -> crate::Result<()> {
        self.db.execute_unprepared(PRUNE).await.map_err(database)?;
        Ok(())
    }
}

/// `grants` selects their IDs.
pub(super) async fn revoke_grants<const N: usize>(
    tx: &impl ConnectionTrait,
    grants: &str,
    values: [Value; N],
) -> crate::Result<()> {
    tx.execute_raw(Statement::from_sql_and_values(
        tx.get_database_backend(),
        format!("INSERT INTO gyrcora_oauth_revocations (grant_id) {grants} ON CONFLICT DO NOTHING"),
        values,
    ))
    .await
    .map_err(database)?;
    Ok(())
}
