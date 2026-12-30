#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod audit;
mod config;
mod credential;
mod document;
mod entity;
mod facts;
pub mod identity;
pub mod ledger;
mod logs;
mod oauth;
mod schema;
mod sealing;
pub mod supply;
mod usage;
pub use usage::{UsageQuery, UsageRecord, UsageScope, VendorExchange};

pub use audit::{AuditEvent, AuditQuery};
pub use config::ConfigSnapshot;
pub use credential::Credential;
pub use facts::{Facts, ModelFacts};
pub use logs::{
    LogAccess, LogDetail, LogEntry, LogQuery, LogSelection, LogStore, LogWrite, Pruned, Retention,
};
pub use oauth::RegisteredClient;
pub use sealing::Sealed;

use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbErr,
    EntityTrait, IntoActiveModel, ModelTrait, SqliteTransactionMode, TransactionOptions,
    TransactionTrait, TryInsertResult,
};
use std::time::Duration;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("expected a sqlite: or postgres: database URL")]
    InvalidUrl,
    /// The expected revision or version is not current, or the ID is taken.
    #[error("the record was changed concurrently")]
    Conflict,
    #[error("cannot encode or decode JSON")]
    Json(#[from] serde_json::Error),
    #[error("database error")]
    Database(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("cannot read a stored log body")]
    Log(#[from] gproxy_observability::Error),
    #[error("cannot allocate an object name")]
    ObjectName,
    #[error("cannot create or read the sealing key")]
    SealingKey,
    #[error("object storage error")]
    Object(#[source] Box<gproxy_file::Error>),
}

pub(crate) fn database(error: DbErr) -> Error {
    Error::Database(Box::new(error))
}

/// A cheap handle to one connection pool. Clone it instead of reconnecting.
#[derive(Debug, Clone)]
pub struct Store {
    db: DatabaseConnection,
}

impl Store {
    pub async fn bootstrap_lock(&self) -> Result<Option<DatabaseTransaction>> {
        use sea_orm::{DbBackend, Statement};

        let backend = self.db.get_database_backend();
        if backend != DbBackend::Postgres {
            return Ok(None);
        }
        let txn = self.begin().await?;
        let stmt = Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_try_advisory_xact_lock(7592174539432871) AS held".to_owned(),
        );
        let row = txn
            .query_one_raw(stmt)
            .await
            .map_err(database)?
            .ok_or(Error::Conflict)?;
        let held: bool = row.try_get("", "held").map_err(database)?;
        if !held {
            return Err(Error::Conflict);
        }
        Ok(Some(txn))
    }

    /// Open the database without changing its schema. See [`Store::sync_schema`].
    pub async fn connect(url: &str) -> Result<Self> {
        // The driver repeats unparseable URLs, including passwords, in its errors.
        let parsed = url::Url::parse(url).map_err(|_| Error::InvalidUrl)?;
        let mut options = ConnectOptions::new(url);
        options.sqlx_logging(false);
        match parsed.scheme() {
            "sqlite" => {
                // An in-memory database lives as long as its only connection.
                options
                    .max_connections(1)
                    .idle_timeout(None::<Duration>)
                    .max_lifetime(None::<Duration>)
                    .map_sqlx_sqlite_opts(|sqlite| sqlite.pragma("journal_mode", "WAL"));
            }
            "postgres" | "postgresql" => {}
            _ => return Err(Error::InvalidUrl),
        }
        let db = Database::connect(options).await.map_err(database)?;
        Ok(Self { db })
    }

    /// Start a write transaction. SQLite takes the write lock up front, so a
    /// read inside cannot be outdated by another process. PostgreSQL callers
    /// lock the rows they decide on.
    pub(crate) async fn begin(&self) -> Result<DatabaseTransaction> {
        self.db
            .begin_with_options(TransactionOptions {
                sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
                ..Default::default()
            })
            .await
            .map_err(database)
    }
}

/// Insert unless the primary key exists. Returns whether the row was added.
pub(crate) async fn insert_new<M>(db: &impl ConnectionTrait, row: M) -> Result<bool>
where
    M: ModelTrait + IntoActiveModel<<M::Entity as EntityTrait>::ActiveModel>,
{
    let inserted = <M::Entity as EntityTrait>::insert(row.into_active_model())
        .on_conflict_do_nothing()
        .exec_without_returning(db)
        .await
        .map_err(database)?;
    Ok(matches!(inserted, TryInsertResult::Inserted(1)))
}
