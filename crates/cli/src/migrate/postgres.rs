//! PostgreSQL as the target of a migration.
use super::{server::connect, source};
use crate::{Result, context};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use url::Url;

pub fn is_url(text: &str) -> bool {
    text.starts_with("postgres://") || text.starts_with("postgresql://")
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sql(text: impl Into<String>) -> Statement {
    Statement::from_string(DbBackend::Postgres, text.into())
}

pub fn parse(url: &str, option: &str) -> Result<Url> {
    // The parser and the driver would repeat the URL with its password.
    let parsed = Url::parse(url).ok().filter(|_| is_url(url));
    parsed.ok_or_else(|| format!("{option} is not a valid postgres:// URL").into())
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
                 WHERE table_schema = current_schema() AND table_name LIKE 'gproxy\\_%')",
            ))
            .await
            .map_err(context("read the new database"))?
            .ok_or("cannot read the new database")?;
        let schema: Option<String> = row.try_get_by_index(0).map_err(context("read schema"))?;
        let schema = schema.ok_or("the database of --database has no schema to write to")?;
        if row.try_get_by_index(1).map_err(context("read schema"))? {
            return Err("the database of --database already has v5 tables".into());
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
