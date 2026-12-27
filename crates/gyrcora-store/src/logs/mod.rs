mod cleanup;
mod delete;
pub(crate) mod entity;
mod read;
mod retention;
pub use retention::{Pruned, Retention};
mod stats;
mod write;

pub use delete::LogSelection;
pub use read::{LogAccess, LogDetail, LogEntry, LogQuery};
pub use write::LogWrite;

use crate::{Error, Result, Store, database};
use gyrcora_file::Operator;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, QueryResult, Statement};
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

    /// Start a transaction. Cleanup excludes writers, so a blob that a writer
    /// has seen cannot vanish before it is referenced. SQLite has one writer in
    /// any case.
    async fn begin(&self, cleanup: bool) -> Result<DatabaseTransaction> {
        let tx = self.store.begin().await?;
        if tx.get_database_backend() == DbBackend::Postgres {
            let lock = if cleanup {
                "SELECT pg_advisory_xact_lock(7381240520)"
            } else {
                "SELECT pg_advisory_xact_lock_shared(7381240520)"
            };
            tx.execute_unprepared(lock).await.map_err(database)?;
        }
        Ok(tx)
    }
}

fn object(error: gyrcora_file::Error) -> Error {
    Error::Object(Box::new(error))
}

async fn query(
    db: &impl ConnectionTrait,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> Result<Vec<QueryResult>> {
    let statement = Statement::from_sql_and_values(db.get_database_backend(), sql, values);
    db.query_all_raw(statement).await.map_err(database)
}

async fn execute(db: &impl ConnectionTrait, sql: &str, values: Vec<sea_orm::Value>) -> Result<u64> {
    let statement = Statement::from_sql_and_values(db.get_database_backend(), sql, values);
    let result = db.execute_raw(statement).await.map_err(database)?;
    Ok(result.rows_affected())
}

/// `$1, $2, ...` for a list of values.
fn placeholders(count: usize) -> String {
    let names: Vec<_> = (1..=count).map(|index| format!("${index}")).collect();
    names.join(", ")
}

fn unsigned(row: &QueryResult, column: &str) -> Result<u64> {
    let value: i64 = row.try_get("", column).map_err(database)?;
    Ok(value.max(0) as u64)
}

/// The database form of an enum without fields.
fn to_name(value: impl Serialize) -> Result<String> {
    Ok(serde_json::from_value(serde_json::to_value(value)?)?)
}

fn from_name<T: DeserializeOwned>(name: String) -> Result<T> {
    Ok(serde_json::from_value(Value::String(name))?)
}
