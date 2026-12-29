//! A v4 database on a PostgreSQL or MySQL server as the source of a migration.
use super::postgres;
use crate::{Result, context};
use futures_util::TryStreamExt;
use sea_orm::{
    AccessMode, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend,
    IsolationLevel, Statement, StreamTrait, TransactionTrait, Value,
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

pub fn is_mysql(text: &str) -> bool {
    text.starts_with("mysql://")
}

pub fn is_url(text: &str) -> bool {
    postgres::is_url(text) || is_mysql(text)
}

pub async fn connect(url: &Url, option: &str) -> Result<DatabaseConnection> {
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

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
    Bool,
    Bytes,
}

impl Kind {
    fn of(column_type: &str) -> Self {
        match column_type.split(['(', ' ']).next().unwrap_or_default() {
            _ if column_type == "tinyint(1)" => Self::Bool,
            "boolean" => Self::Bool,
            "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" => Self::Integer,
            "bytea" | "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => {
                Self::Bytes
            }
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

    fn select(self, column: &str, mysql: bool) -> String {
        match (self, mysql) {
            (Self::Text, false) => format!("{column}::text"),
            (Self::Text, true) => format!("CAST({column} AS CHAR CHARACTER SET utf8mb4)"),
            (Self::Integer, false) => format!("{column}::bigint"),
            (Self::Integer, true) => format!("CAST({column} AS SIGNED)"),
            (Self::Bool | Self::Bytes, _) => column.to_owned(),
        }
    }
}

/// Copy one consistent state of a v4 database to SQLite, so that all databases
/// are migrated by the same code. Returns the rows of every table.
pub async fn copy(url: &str, to: &DatabaseConnection) -> Result<BTreeMap<String, u64>> {
    let read = || context("read the v4 database");
    let write = || context("copy the v4 database");
    let mysql = is_mysql(url);
    // The parser and the driver would repeat the URL with its password.
    let parsed = Url::parse(url).map_err(|_| "--from is not a valid URL")?;
    let db = connect(&parsed, "--from").await?;
    let backend = db.get_database_backend();
    let quoted = |name: &str| match mysql {
        true => format!("`{}`", name.replace('`', "``")),
        false => format!("\"{}\"", name.replace('"', "\"\"")),
    };
    let from = db
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await
        .map_err(read())?;
    let into = to.begin().await.map_err(write())?;

    let mut tables: BTreeMap<String, Vec<(String, Kind)>> = BTreeMap::new();
    let catalog = match mysql {
        true => {
            "SELECT CAST(c.table_name AS CHAR), CAST(c.column_name AS CHAR), \
             CAST(c.column_type AS CHAR) \
             FROM information_schema.columns c \
             JOIN information_schema.tables t \
             ON t.table_schema = c.table_schema AND t.table_name = c.table_name \
             WHERE c.table_schema = DATABASE() AND t.table_type = 'BASE TABLE' \
             ORDER BY c.table_name, c.ordinal_position"
        }
        false => {
            "SELECT c.table_name::text, c.column_name::text, c.data_type::text \
             FROM information_schema.columns c \
             JOIN information_schema.tables t USING (table_schema, table_name) \
             WHERE c.table_schema = current_schema() AND t.table_type = 'BASE TABLE' \
             ORDER BY c.table_name, c.ordinal_position"
        }
    };
    let columns = from
        .query_all_raw(Statement::from_string(backend, catalog))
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
                .query_one_raw(Statement::from_string(
                    backend,
                    format!("SELECT COUNT(*) FROM {name}"),
                ))
                .await
                .map_err(read())?
                .ok_or("the v4 database is incomplete")?;
            let count: i64 = count.try_get_by_index(0).map_err(read())?;
            counts.insert(table, count as u64);
            continue;
        }
        let list = |each: &dyn Fn(&str, Kind) -> String| {
            let columns = columns.iter().map(|(name, kind)| each(name, *kind));
            columns.collect::<Vec<_>>().join(", ")
        };
        into.execute_unprepared(&format!(
            "CREATE TABLE \"{table}\" ({})",
            list(&|column, kind| format!("\"{column}\" {}", kind.sqlite()))
        ))
        .await
        .map_err(write())?;
        let insert = format!(
            "INSERT INTO \"{table}\" VALUES ({})",
            list(&|_, _| "?".into())
        );
        let select = format!(
            "SELECT {} FROM {name}",
            list(&|column, kind| kind.select(&quoted(column), mysql))
        );
        let mut rows = from
            .stream_raw(Statement::from_string(backend, select))
            .await
            .map_err(read())?;
        let mut count = 0;
        while let Some(row) = rows.try_next().await.map_err(read())? {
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
            count += 1;
        }
        drop(rows);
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
