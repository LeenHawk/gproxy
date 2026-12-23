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
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    QuerySelect, QueryTrait, Statement, Value, sea_query::OnConflict,
};

const PRUNE: &str = "
DELETE FROM gpmux_grant_bindings
WHERE NOT EXISTS (
    SELECT 1 FROM gpmux_oauth_entries e
    WHERE e.grant_id = gpmux_grant_bindings.grant_id)";

/// Grants a client obtained on its own behalf.
const CLIENT_GRANTS: &str = "
SELECT DISTINCT grant_id FROM gpmux_oauth_entries
WHERE client_id = $1 AND user_id IS NULL AND grant_id IS NOT NULL";

/// Names the grant to bind by what the issuer returned for it.
#[derive(Clone, Copy)]
pub enum GrantSource<'a> {
    /// An authorization code, or a token issued for a workload assertion.
    Secret(&'a str),
    /// The user code of an approved device.
    UserCode(&'a str),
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
    ) -> Result<()> {
        let filter = match source {
            GrantSource::Secret(secret) => entry::Column::Digest.eq(digest(secret).to_vec()),
            GrantSource::UserCode(code) => {
                entry::Column::UserCode.eq(gpmux_oauth::normalize_user_code(code))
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
        };
        if !insert_new(&tx, row.clone()).await? {
            let bound = binding::Entity::find_by_id(row.grant_id.as_str())
                .one(&tx)
                .await
                .map_err(database)?;
            if bound != Some(row) {
                return Err(crate::Error::Conflict.into());
            }
        }
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    /// The applications a user authorized.
    pub async fn grants(&self, user_id: &str) -> crate::Result<Vec<GrantBinding>> {
        let revoked = revocation::Entity::find()
            .select_only()
            .column(revocation::Column::GrantId)
            .into_query();
        binding::Entity::find()
            .filter(binding::Column::UserId.eq(user_id))
            .filter(binding::Column::GrantId.not_in_subquery(revoked))
            .order_by_asc(binding::Column::GrantId)
            .all(&self.db)
            .await
            .map_err(database)
    }

    /// Revoke a bound grant. Users can only revoke their own.
    pub async fn revoke_grant(&self, operator: Operator<'_>, grant_id: &str) -> Result<()> {
        binding::Entity::find_by_id(grant_id)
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
        Ok(())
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
        format!("INSERT INTO gpmux_oauth_revocations (grant_id) {grants} ON CONFLICT DO NOTHING"),
        values,
    ))
    .await
    .map_err(database)?;
    Ok(())
}
