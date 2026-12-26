//! Turns the v4 database that v5 is started on into a v5 database.
use super::{
    Options, build, discard, postgres,
    source::{self, connect},
    staging,
};
use crate::{Result, config::Config, context};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use std::{
    fs,
    path::{Path, PathBuf},
};

const UPGRADING: &str = "upgrading";
const SCHEMA: &str = "gpmux_upgrading";
const V4_TABLES: &str = "('seaql_migrations', 'provider_models', 'rewrite_rule_sets')";

/// The path in a `sqlite:` URL.
fn sqlite_file(url: &str) -> &str {
    let path = url.strip_prefix("sqlite:").unwrap_or(url);
    let path = path.strip_prefix("//").unwrap_or(path);
    path.split_once('?').map_or(path, |(path, _)| path)
}

async fn is_v4(db: &DatabaseConnection) -> Result<bool> {
    let backend = db.get_database_backend();
    let tables = match backend {
        DbBackend::Postgres => {
            "(SELECT table_name AS name FROM information_schema.tables \
             WHERE table_schema = current_schema()) tables"
        }
        _ => "sqlite_master",
    };
    let row = db
        .query_one_raw(Statement::from_string(
            backend,
            format!(
                "SELECT COUNT(CASE WHEN name IN {V4_TABLES} THEN 1 END), \
                 COUNT(CASE WHEN name = 'gpmux_config' THEN 1 END) FROM {tables}"
            ),
        ))
        .await
        .map_err(context("read the database"))?
        .ok_or("cannot read the database")?;
    let count = |i| {
        row.try_get_by_index::<i64>(i)
            .map_err(context("read tables"))
    };
    Ok(count(0)? == 3 && count(1)? == 0)
}

/// The v4 tables stay as they are, next to the new ones. The new tables appear
/// at once, so an interrupted upgrade starts over.
pub async fn upgrade(config: &Config, data_dir: &Path, database: &str) -> Result<()> {
    let is_postgres = postgres::is_url(database);
    if !is_postgres && database.contains(":memory:") {
        return Ok(());
    }
    let db = connect(database).await?;
    if !is_v4(&db).await? {
        return db.close().await.map_err(context("close the database"));
    }
    if data_dir.join("api.key").exists() {
        return Err(format!(
            "cannot upgrade the v4 database: {} belongs to another database, move it away",
            data_dir.join("api.key").display()
        )
        .into());
    }
    tracing::info!("this is a gproxy v4 database, upgrading it. Its tables are kept");
    let files = data_dir.join("files");
    let options = Options {
        from: match is_postgres {
            true => database.to_owned(),
            false => sqlite_file(database).to_owned(),
        },
        to: data_dir.to_owned(),
        database: is_postgres.then(|| database.to_owned()),
        files: (is_postgres && files.is_dir()).then_some(files),
        public_url: config.public_url.clone(),
        dry_run: false,
    };
    // One upgrade runs at a time, so these can only be left from an earlier one.
    if is_postgres {
        postgres::Target::clear(&db, SCHEMA).await?;
    }
    let staging = staging(data_dir, UPGRADING, true)?;
    let result = run(&options, &db, data_dir, &staging).await;
    discard(&staging);
    result?;
    db.close().await.map_err(context("close the database"))
}

async fn run(options: &Options, db: &DatabaseConnection, to: &Path, staging: &Path) -> Result<()> {
    for name in ["master.key", "admin.token"] {
        if to.join(name).exists() {
            fs::copy(to.join(name), staging.join(name)).map_err(context("read the data_dir"))?;
        }
    }
    let target = match &options.database {
        Some(url) => Some(postgres::Target::create(url, SCHEMA.into()).await?),
        None => None,
    };
    let url = target.as_ref().map(|target| target.url.as_str());
    let report = match build(options, staging, url).await {
        // Without its keys the new database could not be read.
        Ok(report) => place(staging, to, &["master.key", "admin.token", "tokenizers"])
            .map(|()| report)
            .map_err(context("write to the data_dir")),
        Err(error) => Err(error),
    };
    let report = match (report, target) {
        (Ok(report), Some(target)) => {
            target.publish().await?;
            report
        }
        (Ok(report), None) => {
            merge(db, &staging.join("gpmux.db")).await?;
            report
        }
        (Err(error), target) => {
            if let Some(target) = target {
                target.discard().await;
            }
            return Err(error);
        }
    };
    place(staging, to, &["api.key", "migration-report.json"])
        .map_err(context("write to the data_dir"))?;
    print!("{}", report.summary());
    tracing::info!(
        "the v4 database is upgraded, read {}",
        to.join("migration-report.json").display()
    );
    if let (None, Some(url)) = (&options.public_url, &report.public_url) {
        tracing::warn!("v4 had a public URL, add it to gpmux.toml: public_url = {url:?}");
    }
    Ok(())
}

fn place(from: &Path, to: &Path, names: &[&str]) -> std::io::Result<()> {
    for name in names {
        let (from, to) = (from.join(name), to.join(name));
        if from.is_dir() {
            fs::create_dir_all(&to)?;
            let entries = fs::read_dir(&from)?.collect::<std::io::Result<Vec<_>>>()?;
            for entry in entries {
                let name: PathBuf = entry.file_name().into();
                place(&from, &to, &[name.to_str().unwrap_or_default()])?;
            }
        } else if from.exists() {
            fs::rename(from, to)?;
        }
    }
    Ok(())
}

/// Copy the tables of a new SQLite database into the one of v4.
async fn merge(db: &DatabaseConnection, built: &Path) -> Result<()> {
    let failed = || context("write the upgraded database");
    source::execute(
        db,
        Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "ATTACH DATABASE ? AS built",
            [built.to_str().ok_or("paths must be valid UTF-8")?.into()],
        ),
    )
    .await?;
    let tx = db.begin().await.map_err(failed())?;
    tx.execute_unprepared("PRAGMA defer_foreign_keys = ON")
        .await
        .map_err(failed())?;
    let objects = tx
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT type, name, sql FROM built.sqlite_master \
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type = 'table' DESC",
        ))
        .await
        .map_err(failed())?;
    for object in objects {
        let text = |i| object.try_get_by_index::<String>(i).map_err(failed());
        let (kind, name) = (text(0)?, text(1)?);
        tx.execute_unprepared(&text(2)?).await.map_err(failed())?;
        if kind == "table" {
            tx.execute_unprepared(&format!(
                "INSERT INTO main.\"{name}\" SELECT * FROM built.\"{name}\""
            ))
            .await
            .map_err(failed())?;
        }
    }
    tx.commit().await.map_err(failed())?;
    db.execute_unprepared("DETACH DATABASE built")
        .await
        .map(drop)
        .map_err(failed())
}
