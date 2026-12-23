use crate::{Error, Result, Store, database};
use sea_orm::{ConnectionTrait, DbBackend, Statement};

/// Every entry upgrades the previous version. Released entries are never
/// edited. `BYTEA` becomes `BLOB` on SQLite.
const MIGRATIONS: &[&str] = &[V1];

const V1: &str = "
CREATE TABLE gpmux_config (
    id INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    revision BIGINT NOT NULL,
    data TEXT NOT NULL
);
CREATE TABLE gpmux_credentials (
    id TEXT NOT NULL PRIMARY KEY,
    ciphertext BYTEA,
    version BIGINT NOT NULL
);
CREATE TABLE gpmux_users (
    id TEXT NOT NULL PRIMARY KEY,
    enabled BOOLEAN NOT NULL
);
CREATE TABLE gpmux_oauth_clients (
    id TEXT NOT NULL PRIMARY KEY,
    enabled BOOLEAN NOT NULL,
    data TEXT NOT NULL
);
CREATE TABLE gpmux_oauth_trusted_issuers (
    issuer TEXT NOT NULL PRIMARY KEY,
    data TEXT NOT NULL
);
CREATE TABLE gpmux_oauth_entries (
    digest BYTEA NOT NULL PRIMARY KEY,
    kind TEXT NOT NULL,
    client_id TEXT NOT NULL,
    grant_id TEXT,
    user_id TEXT,
    actor_id TEXT,
    user_code TEXT UNIQUE,
    expires_at_ms BIGINT NOT NULL,
    consumed BOOLEAN NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX gpmux_oauth_entries_grant ON gpmux_oauth_entries (grant_id);
CREATE INDEX gpmux_oauth_entries_expiry ON gpmux_oauth_entries (expires_at_ms);
CREATE TABLE gpmux_oauth_revocations (
    grant_id TEXT NOT NULL PRIMARY KEY
);
CREATE TABLE gpmux_oauth_assertions (
    digest BYTEA NOT NULL PRIMARY KEY,
    expires_at_ms BIGINT NOT NULL
);
INSERT INTO gpmux_schema (version) VALUES (1);
";

impl Store {
    /// Create the schema or upgrade it. Safe to call from every instance at
    /// startup; refuses a schema written by a newer version.
    pub async fn migrate(&self) -> Result<()> {
        let tx = self.begin().await?;
        let backend = tx.get_database_backend();
        let postgres = backend == DbBackend::Postgres;
        if postgres {
            tx.execute_unprepared("SELECT pg_advisory_xact_lock(7381240519)")
                .await
                .map_err(database)?;
        }
        tx.execute_unprepared(
            "CREATE TABLE IF NOT EXISTS gpmux_schema (version BIGINT NOT NULL PRIMARY KEY)",
        )
        .await
        .map_err(database)?;
        let current = tx
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT version FROM gpmux_schema",
            ))
            .await
            .map_err(database)?
            .map(|row| row.try_get::<i64>("", "version"))
            .transpose()
            .map_err(database)?;
        let current = current.unwrap_or(0);
        let pending = usize::try_from(current)
            .ok()
            .and_then(|version| MIGRATIONS.get(version..))
            .ok_or(Error::SchemaVersion(current))?;
        for migration in pending {
            let result = if postgres {
                tx.execute_unprepared(migration).await
            } else {
                tx.execute_unprepared(&migration.replace("BYTEA", "BLOB"))
                    .await
            };
            result.map_err(database)?;
        }
        tx.commit().await.map_err(database)
    }
}
