mod cleanup;
pub(crate) mod entity;
mod read;
mod write;

pub use read::{LogAccess, LogDetail, LogEntry, LogQuery};
pub use write::LogWrite;

use crate::{Error, Result, Store, database};
use gpmux_file::Operator;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

/// Exchange logs in the database, with their media in an object store.
///
/// None of its methods belong on the forwarding path.
#[derive(Debug, Clone)]
pub struct LogStore {
    store: Store,
    objects: Operator,
}

impl LogStore {
    /// `objects` must be private. Everything is kept below `logs/`.
    pub fn new(store: Store, objects: Operator) -> Self {
        Self { store, objects }
    }

    /// Start a transaction. Garbage collection excludes writers, so a blob that
    /// a writer has seen cannot vanish before it is referenced. SQLite has one
    /// writer in any case.
    async fn begin(&self, collect: bool) -> Result<DatabaseTransaction> {
        let tx = self.store.begin().await?;
        if tx.get_database_backend() == DbBackend::Postgres {
            let lock = if collect {
                "SELECT pg_advisory_xact_lock(7381240520)"
            } else {
                "SELECT pg_advisory_xact_lock_shared(7381240520)"
            };
            tx.execute_unprepared(lock).await.map_err(database)?;
        }
        Ok(tx)
    }
}

fn object(error: gpmux_file::Error) -> Error {
    Error::Object(Box::new(error))
}

/// The database form of an enum without fields.
fn to_name(value: impl Serialize) -> Result<String> {
    Ok(serde_json::from_value(serde_json::to_value(value)?)?)
}

fn from_name<T: DeserializeOwned>(name: String) -> Result<T> {
    Ok(serde_json::from_value(Value::String(name))?)
}
