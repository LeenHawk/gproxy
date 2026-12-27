use crate::{
    Error, Result, Store, database,
    entity::{assertion, client, client_seed, entry, revocation, trusted_issuer, user},
    identity::entity::client_account,
    insert_new,
};
use gyrcora_oauth::{
    Client, IssuerError, Result as OAuthResult, TrustedIssuer,
    store::{Access, Decision, Digest, Entry, Kind, Lookup},
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    QuerySelect, Select, Statement,
    sea_query::{Expr, OnConflict, Query},
};

/// One statement, so a token, its grant and all policies share a snapshot.
const RESOLVE_ACCESS: &str = "
SELECT e.data AS data, e.expires_at_ms AS expires_at_ms, c.data AS client, a.data AS actor
FROM gyrcora_oauth_entries e
JOIN gyrcora_oauth_clients c ON c.id = e.client_id AND c.enabled
LEFT JOIN gyrcora_oauth_clients a ON a.id = e.actor_id AND a.enabled
LEFT JOIN gyrcora_users u ON u.id = e.user_id
WHERE e.digest = $1 AND e.kind = 'access' AND e.expires_at_ms > $2
  AND (e.user_id IS NULL OR u.enabled)
  AND (e.actor_id IS NULL OR a.id IS NOT NULL)
  AND NOT EXISTS (SELECT 1 FROM gyrcora_oauth_revocations r WHERE r.grant_id = e.grant_id)";

/// Spent codes and refresh tokens stay while their grant has a usable
/// credential. An approved device request expires on its own.
const PRUNE_ENTRIES: &str = "
DELETE FROM gyrcora_oauth_entries
WHERE grant_id IN (SELECT grant_id FROM gyrcora_oauth_revocations)
  OR (expires_at_ms <= $1 AND (kind = 'device' OR NOT consumed))
  OR (consumed AND kind <> 'device' AND NOT EXISTS (
    SELECT 1 FROM gyrcora_oauth_entries e
    WHERE e.grant_id = gyrcora_oauth_entries.grant_id
      AND NOT e.consumed AND e.expires_at_ms > $1))";

const PRUNE_REVOCATIONS: &str = "
DELETE FROM gyrcora_oauth_revocations
WHERE NOT EXISTS (
    SELECT 1 FROM gyrcora_oauth_entries e
    WHERE e.grant_id = gyrcora_oauth_revocations.grant_id)";

const REVOKE_CLIENT: &str = "
INSERT INTO gyrcora_oauth_revocations (grant_id)
SELECT DISTINCT grant_id FROM gyrcora_oauth_entries
WHERE client_id = $1 AND grant_id IS NOT NULL
ON CONFLICT DO NOTHING";

/// A client with its status. The issuer itself only sees enabled ones.
#[derive(Debug, Clone)]
pub struct RegisteredClient {
    pub client: Client,
    pub enabled: bool,
}

impl From<Error> for IssuerError {
    fn from(error: Error) -> Self {
        IssuerError::server_error("authorization store unavailable").with_source(error)
    }
}

/// Administration of the accounts and policies behind the issuer.
impl Store {
    /// Register a user or change their status. Tokens of a disabled user are
    /// rejected at once and work again if the user is enabled before they expire.
    pub async fn set_user_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let row = user::Model {
            id: id.to_owned(),
            username: None,
            password_hash: None,
            enabled,
        };
        user::Entity::insert(row.into_active_model())
            .on_conflict(
                OnConflict::column(user::Column::Id)
                    .update_column(user::Column::Enabled)
                    .to_owned(),
            )
            .exec_without_returning(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }

    /// None for an unknown user.
    pub async fn user_enabled(&self, id: &str) -> Result<Option<bool>> {
        let row = user::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.map(|row| row.enabled))
    }

    /// Every client, including disabled ones.
    pub async fn clients(&self) -> Result<Vec<RegisteredClient>> {
        client::Entity::find()
            .order_by_asc(client::Column::Id)
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(registered)
            .collect()
    }

    /// Whether any client can use the issuer.
    pub async fn has_enabled_client(&self) -> Result<bool> {
        let row = client::Entity::find()
            .filter(client::Column::Enabled.eq(true))
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.is_some())
    }

    /// Validate and add an enabled client. Returns false if the ID is taken.
    pub async fn add_client(&self, client: &Client) -> OAuthResult<bool> {
        client.validate()?;
        Ok(insert_new(&self.db, client_row(client)?).await?)
    }

    /// Change a registration without losing a concurrent change. None for an
    /// unknown client. The ID and the status stay as they are.
    pub async fn update_client(
        &self,
        id: &str,
        change: impl FnOnce(&mut Client) -> OAuthResult<()> + Send,
    ) -> OAuthResult<Option<RegisteredClient>> {
        let tx = self.begin().await?;
        let Some(row) = client::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&tx)
            .await
            .map_err(database)?
        else {
            return Ok(None);
        };
        let mut current = registered(row)?;
        change(&mut current.client)?;
        current.client.id = id.to_owned();
        current.client.validate()?;
        let data = serde_json::to_string(&current.client).map_err(Error::from)?;
        client::Entity::update_many()
            .col_expr(client::Column::Data, Expr::value(data))
            .filter(client::Column::Id.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(Some(current))
    }

    /// Revoke everything issued to a client. Returns whether it exists.
    pub async fn revoke_client(&self, id: &str) -> Result<bool> {
        let tx = self.begin().await?;
        let found = client::Entity::find_by_id(id)
            .one(&tx)
            .await
            .map_err(database)?
            .is_some();
        if found {
            revoke_client(&tx, id).await?;
            tx.commit().await.map_err(database)?;
        }
        Ok(found)
    }

    /// Delete a client and revoke everything issued to it. Returns whether it
    /// existed.
    pub async fn delete_client(&self, id: &str) -> Result<bool> {
        let tx = self.begin().await?;
        let deleted = client::Entity::delete_by_id(id)
            .exec(&tx)
            .await
            .map_err(database)?;
        if deleted.rows_affected == 0 {
            return Ok(false);
        }
        client_account::Entity::delete_by_id(id)
            .exec(&tx)
            .await
            .map_err(database)?;
        revoke_client(&tx, id).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    /// Import clients listed by the host. Each ID is imported once, so later
    /// changes and deletions are kept.
    pub async fn seed_clients(&self, clients: &[Client]) -> OAuthResult<()> {
        for client in clients {
            client.validate()?;
        }
        let tx = self.begin().await?;
        for client in clients {
            let seed = client_seed::Model {
                id: client.id.clone(),
            };
            if !insert_new(&tx, seed).await? {
                continue;
            }
            let row = client_row(client)?;
            if !insert_new(&tx, row.clone()).await? {
                client::Entity::update_many()
                    .col_expr(client::Column::Data, Expr::value(row.data))
                    .filter(client::Column::Id.eq(row.id))
                    .filter(client::Column::Managed.is_null())
                    .exec(&tx)
                    .await
                    .map_err(database)?;
            }
        }
        // The host file used to decide which stored clients worked. Those it
        // no longer lists must not come back.
        client::Entity::update_many()
            .col_expr(client::Column::Enabled, Expr::value(false))
            .filter(client::Column::Managed.is_null())
            .filter(client::Column::Id.is_not_in(clients.iter().map(|client| client.id.as_str())))
            .exec(&tx)
            .await
            .map_err(database)?;
        client::Entity::update_many()
            .col_expr(client::Column::Managed, Expr::value(true))
            .filter(client::Column::Managed.is_null())
            .exec(&tx)
            .await
            .map_err(database)?;
        Ok(tx.commit().await.map_err(database)?)
    }

    /// Returns whether the client exists.
    pub async fn set_client_enabled(&self, id: &str, enabled: bool) -> Result<bool> {
        let updated = client::Entity::update_many()
            .col_expr(client::Column::Enabled, Expr::value(enabled))
            .filter(client::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(updated.rows_affected == 1)
    }

    /// Add an external issuer, or replace it to rotate keys or change workloads.
    pub async fn trust(&self, issuer: &TrustedIssuer) -> Result<()> {
        let row = trusted_issuer::Model {
            issuer: issuer.issuer.clone(),
            data: serde_json::to_string(issuer)?,
        };
        trusted_issuer::Entity::insert(row.into_active_model())
            .on_conflict(
                OnConflict::column(trusted_issuer::Column::Issuer)
                    .update_column(trusted_issuer::Column::Data)
                    .to_owned(),
            )
            .exec_without_returning(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }

    /// Stop accepting assertions. Tokens already issued remain valid.
    pub async fn distrust(&self, issuer: &str) -> Result<()> {
        trusted_issuer::Entity::delete_by_id(issuer)
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }

    /// Delete expired OAuth state. Call it periodically from any instance.
    pub async fn prune_oauth(&self, now_ms: i64) -> Result<()> {
        let tx = self.begin().await?;
        let backend = tx.get_database_backend();
        assertion::Entity::delete_many()
            .filter(assertion::Column::ExpiresAtMs.lte(now_ms))
            .exec(&tx)
            .await
            .map_err(database)?;
        tx.execute_raw(Statement::from_sql_and_values(
            backend,
            PRUNE_ENTRIES,
            [now_ms.into()],
        ))
        .await
        .map_err(database)?;
        // Runs second: an exchange in flight holds its source row, so the first
        // statement waits for it and this one sees the tokens it inserted.
        tx.execute_raw(Statement::from_string(backend, PRUNE_REVOCATIONS))
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)
    }
}

impl gyrcora_oauth::Store for Store {
    async fn client(&self, id: &str) -> OAuthResult<Option<Client>> {
        let row = client::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row
            .filter(|row| row.enabled)
            .map(|row| serde_json::from_str(&row.data))
            .transpose()
            .map_err(Error::from)?)
    }

    async fn register(&self, client: Client) -> OAuthResult<()> {
        if !self.add_client(&client).await? {
            return Err(IssuerError::invalid_client_metadata("duplicate client id"));
        }
        Ok(())
    }

    async fn trusted_issuer(&self, issuer: &str) -> OAuthResult<Option<TrustedIssuer>> {
        let row = trusted_issuer::Entity::find_by_id(issuer)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row
            .map(|row| serde_json::from_str(&row.data))
            .transpose()
            .map_err(Error::from)?)
    }

    async fn allowed(
        &self,
        user_id: Option<&str>,
        client_id: &str,
        scopes: &[String],
        resources: &[String],
    ) -> OAuthResult<bool> {
        if let Some(id) = user_id
            && self.user_enabled(id).await? != Some(true)
        {
            return Ok(false);
        }
        Ok(gyrcora_oauth::Store::client(self, client_id)
            .await?
            .is_some_and(|client| permits(&client, scopes, resources)))
    }

    async fn resolve_access(&self, digest: Digest, now_ms: i64) -> OAuthResult<Option<Access>> {
        let statement = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            RESOLVE_ACCESS,
            [digest.to_vec().into(), now_ms.into()],
        );
        let Some(row) = self.db.query_one_raw(statement).await.map_err(database)? else {
            return Ok(None);
        };
        let data: String = row.try_get("", "data").map_err(database)?;
        let Kind::Access(grant) = serde_json::from_str::<Kind>(&data).map_err(Error::from)? else {
            return Ok(None);
        };
        let client: String = row.try_get("", "client").map_err(database)?;
        let actor: Option<String> = row.try_get("", "actor").map_err(database)?;
        for data in [Some(client), actor].into_iter().flatten() {
            let client: Client = serde_json::from_str(&data).map_err(Error::from)?;
            if !permits(&client, &grant.scopes, &grant.resources) {
                return Ok(None);
            }
        }
        Ok(Some(Access {
            grant,
            expires_at_ms: row.try_get("", "expires_at_ms").map_err(database)?,
        }))
    }

    async fn insert(&self, entry: Entry) -> OAuthResult<()> {
        Ok(insert_entry(&self.db, &entry).await?)
    }

    async fn find(&self, lookup: Lookup<'_>) -> OAuthResult<Option<Entry>> {
        let filter = match lookup {
            Lookup::Digest(digest) => entry::Column::Digest.eq(digest.to_vec()),
            Lookup::UserCode(code) => entry::Column::UserCode.eq(code),
        };
        let row = unrevoked()
            .filter(filter)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.map(from_row).transpose()?)
    }

    async fn poll_device(
        &self,
        digest: Digest,
        client_id: &str,
        now_ms: i64,
    ) -> OAuthResult<Option<Entry>> {
        let tx = self.begin().await?;
        let Some(mut entry) = lock_entry(&tx, digest).await? else {
            return Ok(None);
        };
        let Kind::Device(device) = &mut entry.kind else {
            return Ok(None);
        };
        if device.client_id != client_id {
            return Ok(None);
        }
        if !entry.consumed && entry.expires_at_ms > now_ms && device.decision != Decision::Denied {
            let advanced = device.polling.advance(now_ms);
            update_entry(&tx, &entry).await?;
            tx.commit().await.map_err(database)?;
            advanced?;
        }
        Ok(Some(entry))
    }

    async fn decide(&self, digest: Digest, decision: Decision, now_ms: i64) -> OAuthResult<bool> {
        let tx = self.begin().await?;
        let Some(mut entry) = lock_entry(&tx, digest).await? else {
            return Ok(false);
        };
        let Kind::Device(device) = &mut entry.kind else {
            return Ok(false);
        };
        if entry.expires_at_ms <= now_ms || device.decision != Decision::Pending {
            return Ok(false);
        }
        device.decision = decision;
        update_entry(&tx, &entry).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    async fn exchange(
        &self,
        source: &Entry,
        access: Entry,
        refresh: Option<Entry>,
        now_ms: i64,
    ) -> OAuthResult<bool> {
        let tx = self.begin().await?;
        let Some(mut current) = lock_entry(&tx, source.digest).await? else {
            return Ok(false);
        };
        if current.consumed {
            if let Kind::Code { grant, .. } | Kind::Refresh(grant) = &current.kind {
                revoke(&tx, &grant.id).await?;
                tx.commit().await.map_err(database)?;
            }
            return Ok(false);
        }
        // Only the polling schedule may differ from the caller's copy.
        if current.kind.grant() != source.kind.grant() || current.expires_at_ms <= now_ms {
            return Ok(false);
        }
        current.consumed = true;
        update_entry(&tx, &current).await?;
        for token in [Some(access), refresh].into_iter().flatten() {
            insert_entry(&tx, &token).await?;
        }
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    async fn derive_access(&self, source: Digest, access: Entry, now_ms: i64) -> OAuthResult<bool> {
        let tx = self.begin().await?;
        let Some(original) = lock_entry(&tx, source).await? else {
            return Ok(false);
        };
        let (Kind::Access(grant), Kind::Access(derived)) = (&original.kind, &access.kind) else {
            return Ok(false);
        };
        if grant.id != derived.id || original.expires_at_ms <= now_ms {
            return Ok(false);
        }
        insert_entry(&tx, &access).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    async fn redeem_assertion(
        &self,
        assertion: Digest,
        expires_at_ms: i64,
        access: Entry,
    ) -> OAuthResult<bool> {
        let tx = self.begin().await?;
        let row = assertion::Model {
            digest: assertion.to_vec(),
            expires_at_ms,
        };
        if !insert_new(&tx, row).await? {
            return Ok(false);
        }
        insert_entry(&tx, &access).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    async fn revoke(&self, grant_id: &str) -> OAuthResult<()> {
        Ok(revoke(&self.db, grant_id).await?)
    }
}

fn permits(client: &Client, scopes: &[String], resources: &[String]) -> bool {
    scopes.iter().all(|scope| client.scopes.contains(scope))
        && resources.iter().all(|r| client.resources.contains(r))
}

fn client_row(client: &Client) -> Result<client::Model> {
    Ok(client::Model {
        id: client.id.clone(),
        enabled: true,
        data: serde_json::to_string(client)?,
        managed: Some(true),
    })
}

fn registered(row: client::Model) -> Result<RegisteredClient> {
    Ok(RegisteredClient {
        client: serde_json::from_str(&row.data)?,
        enabled: row.enabled,
    })
}

fn to_row(entry: &Entry) -> Result<entry::Model> {
    let grant = entry.kind.grant();
    let (kind, client_id, user_code) = match &entry.kind {
        Kind::Code { grant, .. } => ("code", &grant.client_id, None),
        Kind::Device(device) => ("device", &device.client_id, Some(device.user_code.clone())),
        Kind::Access(grant) => ("access", &grant.client_id, None),
        Kind::Refresh(grant) => ("refresh", &grant.client_id, None),
    };
    Ok(entry::Model {
        digest: entry.digest.to_vec(),
        kind: kind.to_owned(),
        client_id: client_id.clone(),
        grant_id: grant.map(|grant| grant.id.clone()),
        user_id: grant.and_then(|grant| grant.user_id.clone()),
        actor_id: grant.and_then(|grant| grant.actor.clone()),
        user_code,
        expires_at_ms: entry.expires_at_ms,
        consumed: entry.consumed,
        data: serde_json::to_string(&entry.kind)?,
    })
}

fn from_row(row: entry::Model) -> Result<Entry> {
    Ok(Entry {
        digest: row
            .digest
            .try_into()
            .map_err(|_| Error::Database("malformed credential digest".into()))?,
        expires_at_ms: row.expires_at_ms,
        kind: serde_json::from_str(&row.data)?,
        consumed: row.consumed,
    })
}

fn unrevoked() -> Select<entry::Entity> {
    use sea_orm::sea_query::ExprTrait;

    let revocations = Query::select()
        .column(revocation::Column::GrantId)
        .from(revocation::Entity)
        .and_where(
            Expr::col((revocation::Entity, revocation::Column::GrantId))
                .equals((entry::Entity, entry::Column::GrantId)),
        )
        .to_owned();
    entry::Entity::find().filter(Expr::not_exists(revocations))
}

/// Hold the row until the transaction ends. SQLite is already locked.
async fn lock_entry(tx: &impl ConnectionTrait, digest: Digest) -> Result<Option<Entry>> {
    unrevoked()
        .filter(entry::Column::Digest.eq(digest.to_vec()))
        .lock_exclusive()
        .one(tx)
        .await
        .map_err(database)?
        .map(from_row)
        .transpose()
}

async fn insert_entry(db: &impl ConnectionTrait, entry: &Entry) -> Result<()> {
    entry::Entity::insert(to_row(entry)?.into_active_model())
        .exec_without_returning(db)
        .await
        .map_err(database)?;
    Ok(())
}

async fn update_entry(tx: &impl ConnectionTrait, entry: &Entry) -> Result<()> {
    let row = to_row(entry)?;
    entry::Entity::update_many()
        .col_expr(entry::Column::GrantId, Expr::value(row.grant_id))
        .col_expr(entry::Column::UserId, Expr::value(row.user_id))
        .col_expr(entry::Column::ActorId, Expr::value(row.actor_id))
        .col_expr(entry::Column::Consumed, Expr::value(row.consumed))
        .col_expr(entry::Column::Data, Expr::value(row.data))
        .filter(entry::Column::Digest.eq(row.digest))
        .exec(tx)
        .await
        .map_err(database)?;
    Ok(())
}

async fn revoke(db: &impl ConnectionTrait, grant_id: &str) -> Result<()> {
    let row = revocation::Model {
        grant_id: grant_id.to_owned(),
    };
    insert_new(db, row).await?;
    Ok(())
}

async fn revoke_client(tx: &impl ConnectionTrait, id: &str) -> Result<()> {
    // Runs first: it waits for an approval or exchange in flight, so the next
    // statement sees the grant that one leaves behind.
    entry::Entity::delete_many()
        .filter(entry::Column::ClientId.eq(id))
        .filter(entry::Column::Kind.eq("device"))
        .exec(tx)
        .await
        .map_err(database)?;
    tx.execute_raw(Statement::from_sql_and_values(
        tx.get_database_backend(),
        REVOKE_CLIENT,
        [id.into()],
    ))
    .await
    .map_err(database)?;
    Ok(())
}
