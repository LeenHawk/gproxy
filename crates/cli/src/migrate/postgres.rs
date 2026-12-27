//! PostgreSQL on either side of a migration.
use super::source;
use crate::{Result, context};
use sea_orm::{
    AccessMode, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend,
    IsolationLevel, Statement, TransactionTrait, Value,
};
use std::collections::BTreeMap;
use url::Url;

/// Large tables that no part of the migration reads. Their rows are only counted.
const COUNTED: [&str; 10] = [
    "audit_events",
    "capture_blobs",
    "capture_bodies",
    "capture_body_blobs",
    "capture_links",
    "downstream_events",
    "downstream_records",
    "protocol_states",
    "upstream_events",
    "upstream_records",
];

const PAGE: usize = 1000;

pub fn is_url(text: &str) -> bool {
    text.starts_with("postgres://") || text.starts_with("postgresql://")
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sql(text: impl Into<String>) -> Statement {
    Statement::from_string(DbBackend::Postgres, text.into())
}

async fn connect(url: &Url, option: &str) -> Result<DatabaseConnection> {
    let mut options = ConnectOptions::new(url.as_str());
    options.max_connections(1).sqlx_logging(false);
    Database::connect(options).await.map_err(|error| {
        let error = error.to_string();
        let quotes = url.password().is_some_and(|secret| error.contains(secret));
        match quotes {
            true => format!("cannot connect to the database of {option}").into(),
            false => format!("cannot connect to the database of {option}: {error}").into(),
        }
    })
}

pub fn parse(url: &str, option: &str) -> Result<Url> {
    // The parser and the driver would repeat the URL with its password.
    Url::parse(url)
        .ok()
        .filter(|_| is_url(url))
        .ok_or_else(|| format!("{option} is not a valid postgres:// URL").into())
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
    Bool,
    Bytes,
}

impl Kind {
    fn of(data_type: &str) -> Self {
        match data_type {
            "smallint" | "integer" | "bigint" => Self::Integer,
            "boolean" => Self::Bool,
            "bytea" => Self::Bytes,
            _ => Self::Text,
        }
    }

    fn sqlite(self) -> &'static str {
        match self {
            Self::Text => "TEXT",
            Self::Integer => "BIGINT",
            Self::Bool => "BOOLEAN",
            Self::Bytes => "BLOB",
        }
    }

    fn cast(self) -> &'static str {
        match self {
            Self::Text => "::text",
            Self::Integer => "::bigint",
            Self::Bool | Self::Bytes => "",
        }
    }
}

/// Copy one consistent state of a v4 database to SQLite, so that both databases
/// are migrated by the same code. Returns the rows of every table.
pub async fn copy(url: &str, to: &DatabaseConnection) -> Result<BTreeMap<String, u64>> {
    let read = || context("read the v4 database");
    let write = || context("copy the v4 database");
    let db = connect(&parse(url, "--from")?, "--from").await?;
    let from = db
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await
        .map_err(read())?;
    let into = to.begin().await.map_err(write())?;

    let mut tables: BTreeMap<String, Vec<(String, Kind)>> = BTreeMap::new();
    let columns = from
        .query_all_raw(sql(
            "SELECT c.table_name::text, c.column_name::text, c.data_type::text \
             FROM information_schema.columns c \
             JOIN information_schema.tables t USING (table_schema, table_name) \
             WHERE c.table_schema = current_schema() AND t.table_type = 'BASE TABLE' \
             ORDER BY c.table_name, c.ordinal_position",
        ))
        .await
        .map_err(read())?;
    for row in columns {
        let text = |i| row.try_get_by_index::<String>(i).map_err(read());
        tables
            .entry(text(0)?)
            .or_default()
            .push((text(1)?, Kind::of(&text(2)?)));
    }
    if !tables.contains_key("seaql_migrations") {
        return Err("--from is not a v4 database".into());
    }

    let mut counts = BTreeMap::new();
    for (table, columns) in tables {
        let name = quoted(&table);
        if COUNTED.contains(&table.as_str()) {
            let count = from
                .query_one_raw(sql(format!("SELECT COUNT(*) FROM {name}")))
                .await
                .map_err(read())?
                .ok_or("the v4 database is incomplete")?;
            let count: i64 = count.try_get_by_index(0).map_err(read())?;
            counts.insert(table, count as u64);
            continue;
        }
        let list = |each: &dyn Fn(&str, Kind) -> String| {
            let columns = columns
                .iter()
                .map(|(name, kind)| each(&quoted(name), *kind));
            columns.collect::<Vec<_>>().join(", ")
        };
        into.execute_unprepared(&format!(
            "CREATE TABLE {name} ({})",
            list(&|column, kind| format!("{column} {}", kind.sqlite()))
        ))
        .await
        .map_err(write())?;
        // The driver remembers the column types of a statement by its text.
        let cursor = quoted(&format!("v4_{table}"));
        from.execute_unprepared(&format!(
            "DECLARE {cursor} NO SCROLL CURSOR FOR SELECT {} FROM {name}",
            list(&|column, kind| format!("{column}{}", kind.cast()))
        ))
        .await
        .map_err(read())?;
        let insert = format!("INSERT INTO {name} VALUES ({})", list(&|_, _| "?".into()));
        let mut count = 0;
        loop {
            let rows = from
                .query_all_raw(sql(format!("FETCH {PAGE} FROM {cursor}")))
                .await
                .map_err(read())?;
            for row in &rows {
                let values = columns.iter().enumerate().map(|(i, (_, kind))| {
                    Ok(match kind {
                        Kind::Text => row.try_get_by_index::<Option<String>>(i)?.into(),
                        Kind::Integer => row.try_get_by_index::<Option<i64>>(i)?.into(),
                        Kind::Bool => row.try_get_by_index::<Option<bool>>(i)?.into(),
                        Kind::Bytes => row.try_get_by_index::<Option<Vec<u8>>>(i)?.into(),
                    })
                });
                let values: Vec<Value> = values
                    .collect::<std::result::Result<_, sea_orm::DbErr>>()
                    .map_err(read())?;
                into.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    &insert,
                    values,
                ))
                .await
                .map_err(write())?;
            }
            count += rows.len() as u64;
            if rows.len() < PAGE {
                break;
            }
        }
        from.execute_unprepared(&format!("CLOSE {cursor}"))
            .await
            .map_err(read())?;
        if table == "usage_records" {
            into.execute_unprepared("CREATE INDEX usage_order ON usage_records (request_id)")
                .await
                .map_err(write())?;
        }
        counts.insert(table, count);
    }
    into.commit().await.map_err(write())?;
    from.rollback().await.map_err(read())?;
    db.close().await.map_err(read())?;
    Ok(counts)
}

/// A new v5 database in PostgreSQL. It is built in a schema of its own, which
/// makes it appear at once or not at all.
pub struct Target {
    db: DatabaseConnection,
    schema: String,
    staging: String,
    /// Opens the staging schema.
    pub url: String,
}

impl Target {
    pub async fn create(url: &str, staging: String) -> Result<Self> {
        let parsed = parse(url, "--database")?;
        let db = connect(&parsed, "--database").await?;
        let row = db
            .query_one_raw(sql(
                "SELECT current_schema()::text, EXISTS (SELECT 1 FROM information_schema.tables \
                 WHERE table_schema = current_schema() AND table_name LIKE 'gyrcora\\_%')",
            ))
            .await
            .map_err(context("read the new database"))?
            .ok_or("cannot read the new database")?;
        let schema: Option<String> = row.try_get_by_index(0).map_err(context("read schema"))?;
        let schema = schema.ok_or("the database of --database has no schema to write to")?;
        if row.try_get_by_index(1).map_err(context("read schema"))? {
            return Err("the database of --database already has gyrcora tables".into());
        }
        source::execute(&db, sql(format!("CREATE SCHEMA {staging}"))).await?;
        let mut url = parsed;
        url.query_pairs_mut()
            .append_pair("options[search_path]", &staging)
            // Publishing waits for all of it to be on disk.
            .append_pair("options[synchronous_commit]", "off");
        Ok(Self {
            db,
            schema,
            staging,
            url: url.into(),
        })
    }

    /// Remove what an interrupted upgrade left behind.
    pub async fn clear(db: &DatabaseConnection, staging: &str) -> Result<()> {
        source::execute(db, sql(format!("DROP SCHEMA IF EXISTS {staging} CASCADE"))).await
    }

    pub async fn publish(self) -> Result<()> {
        let failed = || context("publish the new database");
        let tx = self.db.begin().await.map_err(failed())?;
        let tables = tx
            .query_all_raw(sql(format!(
                "SELECT table_name::text FROM information_schema.tables \
                 WHERE table_schema = '{}'",
                self.staging
            )))
            .await
            .map_err(failed())?;
        for row in tables {
            let table: String = row.try_get_by_index(0).map_err(failed())?;
            tx.execute_unprepared(&format!(
                "ALTER TABLE {}.{} SET SCHEMA {}",
                self.staging,
                quoted(&table),
                quoted(&self.schema)
            ))
            .await
            .map_err(failed())?;
        }
        // Refused if anything is left in it.
        tx.execute_unprepared(&format!("DROP SCHEMA {}", self.staging))
            .await
            .map_err(failed())?;
        tx.commit().await.map_err(failed())
    }

    pub async fn discard(self) {
        let drop = format!("DROP SCHEMA {} CASCADE", self.staging);
        if let Err(error) = self.db.execute_unprepared(&drop).await {
            eprintln!("cannot remove the schema {}: {error}", self.staging);
        }
    }
}
