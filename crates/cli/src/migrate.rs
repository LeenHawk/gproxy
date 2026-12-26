//! `gpmux migrate`: build a v5 data directory from an offline v4 database or a v4
//! configuration export.
//!
//! The source is only read. Everything is written to a staging directory that
//! takes its final name after the result has been checked.
mod accounts;
mod channel;
mod clients;
mod document;
mod export;
mod instance;
mod mcp;
mod network;
mod operations;
mod postgres;
mod prices;
mod report;
mod rewrites;
mod source;
mod upgrade;
mod usage;

use crate::{Result, bootstrap, config::Config, context, secrets};
use accounts::Accounts;
use document::{Builder, Data};
use gpmux::{
    TokenizerManager,
    cache::MemoryCache,
    channel::builtin::Material,
    config::{EndpointFactory, Host, Logs, Manager},
    engine::{LogWriter, execution::Endpoint},
    file,
    observability::Redactor,
    standard::{Channels, Credentials, Profile},
    store::{LogStore, Store},
};
use network::Network;
use report::Report;
use sea_orm::{ConnectOptions, Database, DbBackend, Statement};
use serde_json::{Value, json};
use source::{MasterKey, Source};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::Write,
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    sync::Arc,
};
pub use upgrade::upgrade;

const HELP: &str = "\
Usage: gpmux migrate --from SOURCE --to NEW_DIR [--database URL] [--dry-run]

Build a new data directory from a gproxy v4 database, or from the JSON of
`gproxy export`. An export has the configuration only, no users, keys,
permissions or usage. Stop v4 first.

Options:
  --from SOURCE   A v4 SQLite file, postgres://USER@HOST/DATABASE or an export.
                  It is only read
  --to DIR        Must not exist or must be empty
  --database URL  Write to this PostgreSQL database instead of SQLite in DIR. It
                  must not contain gpmux tables
  --files DIR     The v4 files directory. By default `files` next to a v4 SQLite
                  file
  --dry-run       Do and check everything, then keep nothing
  -h, --help      Print help

Environment:
  GPROXY_MASTER_KEY   The v4 master key, if v4 encrypted its secrets
  PGPASSWORD          The password of a PostgreSQL URL that has none
  GPMUX_MASTER_KEY, GPMUX_ADMIN_TOKEN   Used instead of generated ones
";

/// Tables without a v5 counterpart still hold rows someone may look for.
const LEFT_BEHIND: &str = "not migrated, see migration.md";

struct Options {
    from: String,
    to: PathBuf,
    database: Option<String>,
    files: Option<PathBuf>,
    /// Used instead of the one of v4.
    public_url: Option<String>,
    dry_run: bool,
}

/// `args` follow the command name.
pub fn main(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let (mut from, mut to, mut dry_run) = (None, None, false);
    let (mut database, mut files) = (None, None);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                print!("{HELP}");
                return Ok(());
            }
            Some("--from") => from = args.next(),
            Some("--to") => to = args.next(),
            Some("--database") => {
                database = Some(utf8(args.next().ok_or("--database needs a URL")?)?);
            }
            Some("--files") => files = Some(args.next().ok_or("--files needs a directory")?.into()),
            Some("--dry-run") => dry_run = true,
            _ => return Err("unknown argument, see gpmux migrate --help".into()),
        }
    }
    let options = Options {
        from: utf8(from.ok_or("--from needs a v4 database or export")?)?,
        to: to.ok_or("--to needs a new directory")?.into(),
        database,
        files,
        public_url: None,
        dry_run,
    };
    let to = std::path::absolute(&options.to).map_err(context("resolve --to"))?;
    let taken = match fs::read_dir(&to) {
        Ok(mut entries) => entries.next().is_some(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    };
    if taken {
        return Err(format!("{} exists and is not an empty directory", to.display()).into());
    }

    let staging = staging(&to, &format!("migrating-{}", std::process::id()), false)?;
    let migrated = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|runtime| runtime.block_on(migrate(&options, &staging)));
    let report = match migrated {
        Ok(report) => report,
        Err(error) => {
            discard(&staging);
            return Err(error);
        }
    };
    print!("{}", report.summary());
    if options.dry_run {
        discard(&staging);
        for warning in &report.warnings {
            println!("- {warning}");
        }
        println!("dry run: nothing was kept");
        return Ok(());
    }
    if to.exists() {
        fs::remove_dir(&to).map_err(context("replace the empty directory"))?;
    }
    fs::rename(&staging, &to).map_err(|error| {
        format!(
            "cannot rename {} to {}: {error}",
            staging.display(),
            to.display()
        )
    })?;
    let dir = to.display();
    println!("read {dir}/migration-report.json, then start: gpmux serve -c {dir}/gpmux.toml");
    Ok(())
}

fn utf8(text: OsString) -> Result<String> {
    text.into_string()
        .map_err(|_| "arguments must be valid UTF-8".into())
}

/// A private directory next to the target, so that renaming it is atomic.
fn staging(to: &Path, suffix: &str, replace: bool) -> Result<PathBuf> {
    let mut name = to
        .file_name()
        .ok_or("--to needs a directory name")?
        .to_owned();
    name.push(format!(".{suffix}"));
    let staging = to.with_file_name(name);
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(context("create the parent of --to"))?;
    }
    if replace && staging.is_dir() {
        fs::remove_dir_all(&staging).map_err(context("remove an interrupted upgrade"))?;
    }
    private_dir(&staging)?;
    Ok(staging)
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()).into())
}

fn discard(staging: &Path) {
    if let Err(error) = fs::remove_dir_all(staging) {
        eprintln!("cannot remove {}: {error}", staging.display());
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    secrets::create(path)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .map_err(|error| format!("cannot write {}: {error}", path.display()).into())
}

async fn migrate(options: &Options, dir: &Path) -> Result<Report> {
    let Some(url) = &options.database else {
        return build(options, dir, None).await;
    };
    let target =
        postgres::Target::create(url, format!("gpmux_migrating_{}", std::process::id())).await?;
    match build(options, dir, Some(&target.url)).await {
        Ok(report) if !options.dry_run => {
            target.publish().await?;
            Ok(report)
        }
        result => {
            target.discard().await;
            result
        }
    }
}

/// `database` is the PostgreSQL URL to write to.
async fn build(options: &Options, dir: &Path, database: Option<&str>) -> Result<Report> {
    let mut report = Report {
        dry_run: options.dry_run,
        ..Default::default()
    };
    let master = MasterKey::from_env()?;
    let now = bootstrap::now_ms();
    let (source, mut data, accounts) =
        if postgres::is_url(&options.from) || export::is_database(Path::new(&options.from))? {
            let source = Source::open(&options.from, dir).await?;
            report.source = "v4 database";
            source.count(&mut report).await?;
            let data = Data::read(&source).await?;
            let accounts = Accounts::read(&source).await?;
            (Some(source), data, accounts)
        } else {
            let data = export::read(Path::new(&options.from), &mut report)?;
            (None, data, Accounts::default())
        };

    let servers = mcp::Servers::take(source.as_ref(), &mut data, &mut report).await?;

    let url = match database {
        Some(url) => url.to_owned(),
        None => {
            let file = dir.join("gpmux.db");
            secrets::create(&file).map_err(context("create the new database"))?;
            source::sqlite_path(&file)?
        }
    };
    let store = Store::connect(&url)
        .await
        .map_err(context("open the new database"))?;
    store
        .sync_schema()
        .await
        .map_err(context("create schema"))?;
    let vault = Credentials::new(store.clone(), secrets::master_key(dir, true)?);
    secrets::admin_token(dir, true)?;
    bootstrap::administrator(&store, dir).await?;

    let mut config = configuration(&data, &mut report);
    report.public_url = config.public_url.clone();
    if options.public_url.is_some() {
        config.public_url = options.public_url.clone();
    }
    let exported = source.is_none();
    let mut builder = Builder::new(&data, &accounts.keys, &accounts.teams, &config, exported);
    builder.build(&mut report)?;
    builder.team_groups(&accounts.team_users());
    builder.administrators(accounts.administrators());
    instance::settings(&data.settings, &mut builder.document, &mut report);
    clients::settings(&data.settings, &mut builder.document, &mut report);
    clients::allowlists(&accounts, &mut builder.document, &mut report);

    let ids = credentials(&master, &data, &vault, &mut report).await?;
    rewrites::convert(&data, &mut builder.document, &mut report);
    let mut operations = operations::convert(&data, &vault, &mut report);
    let mut network = Network::convert(&data, &vault, &mut report).await?;
    let policies = servers
        .convert(
            &master,
            &vault,
            &mut network,
            &mut builder,
            &accounts.keys,
            &mut report,
        )
        .await?;
    let mut profiles = BTreeMap::new();
    for provider in &mut builder.document.providers {
        let row = data.providers.iter().find(|row| row.id == provider.id);
        let row = row.expect("built from it");
        let mut profile = document::profile(row, &data.credentials)?;
        channel::settings(row, provider, &mut profile, &mut report);
        let settings = operations.remove(&provider.id).unwrap_or_default();
        provider.operation_routes = Some(settings.routes);
        profile["endpoints"] = json!(settings.endpoints);
        let usable = match network.refused.get(&provider.id) {
            Some(reason) => Err(reason.clone()),
            None => usable(&vault, provider, &profile).await,
        };
        match usable {
            Ok(endpoint) => {
                if let Some(endpoint) = endpoint {
                    operations::settle(provider, endpoint.as_ref(), &mut report);
                }
                profiles.insert(provider.id.clone(), serde_json::from_value(profile)?);
            }
            Err(reason) => {
                provider.enabled = false;
                provider.profile = None;
                report.warn(format!(
                    "provider {}: disabled and without a profile, v5 cannot use it: {reason}",
                    provider.name
                ));
            }
        }
    }
    network.apply(&mut builder.document);
    for (provider, facts) in document::facts(&data)? {
        store
            .set_model_facts(provider, &facts)
            .await
            .map_err(context("import model metadata"))?;
    }

    if let Some(source) = &source {
        let beside = Path::new(&options.from).with_file_name("files");
        let files = match &options.files {
            Some(files) => Some(files),
            None => (!postgres::is_url(&options.from)).then_some(&beside),
        };
        let manager = TokenizerManager::sealed(
            Default::default(),
            Some(storage(dir, "tokenizers")?),
            Some(Arc::new(vault.clone())),
        )
        .map_err(context("open tokenizer storage"))?;
        instance::tokenizers(
            source,
            files.map(PathBuf::as_path),
            &manager,
            &master,
            &data.settings,
            &mut builder.document,
            &mut report,
        )
        .await?;
    } else if data.settings.default_vocabulary_file_id.is_some() {
        report.warn("settings: the default tokenizer vocabulary is not in the export, upload it");
    }

    let mut connection = ConnectOptions::new(url);
    connection.max_connections(1).sqlx_logging(false);
    let db = Database::connect(connection)
        .await
        .map_err(context("open the new database"))?;
    accounts
        .import(
            &store,
            &db,
            &master,
            &builder.suspended,
            &policies,
            &mut report,
        )
        .await?;
    if let Some(source) = source {
        usage::import(&source, &store, &accounts, &mut report).await?;
        usage::windows(&source, &store, &data, &accounts, now, &mut report).await?;
        usage::reconcile(&source, &db, &mut report).await?;
        usage::cycles(&source, &store, &data, now, &mut report).await?;
        source.close().await?;
    }

    let mut file = json!({
        "data_dir": ".",
    });
    if let Some(url) = &options.database {
        file["database_url"] = json!(url);
    }
    if let Some(url) = &config.public_url {
        file["public_url"] = json!(url);
    }
    let text = toml::to_string(&file).map_err(context("write gpmux.toml"))?;
    publish(profiles, dir, store, vault.clone(), builder.document).await?;
    for id in ids {
        vault
            .verify(&id)
            .await
            .map_err(context("verify credential"))?;
    }
    write(&dir.join("gpmux.toml"), &text)?;

    for table in report.tables.values_mut() {
        if table.migrated == 0 && table.skipped.is_empty() && table.rows > 0 {
            table.skipped.insert(LEFT_BEHIND.to_owned(), table.rows);
        }
    }
    let open = report.unaccounted();
    if !open.is_empty() {
        return Err(format!("rows are unaccounted for in {}", open.join(", ")).into());
    }
    write(
        &dir.join("migration-report.json"),
        &serde_json::to_string_pretty(&report)?,
    )?;
    if database.is_none() {
        let checkpoint =
            Statement::from_string(DbBackend::Sqlite, "PRAGMA wal_checkpoint(TRUNCATE)");
        source::execute(&db, checkpoint).await?;
    }
    db.close()
        .await
        .map_err(context("close the new database"))?;
    Ok(report)
}

fn configuration(data: &Data, report: &mut Report) -> Config {
    let mut config = Config::default();
    let Some(url) = data.settings.public_base_url.as_deref() else {
        return config;
    };
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix("/v1").unwrap_or(url);
    let plain = url::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    });
    if plain {
        config.public_url = Some(url.to_owned());
    } else if !url.is_empty() {
        report.warn("settings: the public URL is not a plain HTTP(S) URL and is left out");
    }
    config
}

/// Both versions keep the same credential JSON per channel.
async fn credentials(
    master: &MasterKey,
    data: &Data,
    vault: &Credentials,
    report: &mut Report,
) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for row in &data.credentials {
        if row.secret.is_empty() {
            report.skipped("credentials", "the source has no secret for it");
            report.warn(format!(
                "credential {}: has no secret. Store one under this ID, then enable its provider",
                row.id
            ));
            continue;
        }
        let material = Material {
            auth_kind: row.auth_kind.clone(),
            secret: master.unseal(&row.id, &row.secret)?,
            metadata: serde_json::from_str(&row.metadata)
                .map_err(|_| format!("credential {}: malformed metadata", row.id))?,
            expires_at_ms: row.expires_at_ms,
        };
        vault
            .put(&row.id, &serde_json::to_string(&material)?, None)
            .await
            .map_err(|error| format!("cannot store credential {}: {error}", row.id))?;
        report.migrated("credentials");
        ids.push(row.id.clone());
    }
    Ok(ids)
}

/// The channel of the provider, if it has credentials to build it with.
async fn usable(
    vault: &Credentials,
    provider: &gpmux::config::Provider,
    profile: &Value,
) -> std::result::Result<Option<Arc<dyn Endpoint>>, String> {
    let parsed: Profile = serde_json::from_value(profile.clone()).map_err(|e| e.to_string())?;
    let profiles = BTreeMap::from([(provider.id.clone(), parsed)]);
    let channels = Channels::new(vault.clone(), profiles).map_err(str::to_owned)?;
    if provider.credentials.is_empty() {
        return Ok(None);
    }
    let built = channels.build(provider).await;
    built.map(Some).map_err(|error| error.to_string())
}

fn storage(dir: &Path, name: &str) -> Result<file::Operator> {
    let path = dir.join(name);
    if !path.is_dir() {
        private_dir(&path)?;
    }
    file::filesystem(path.to_str().ok_or("paths must be valid UTF-8")?)
        .map_err(context("open file storage"))
}

/// Store encrypted connections before publishing their routing references.
async fn publish(
    profiles: BTreeMap<String, Profile>,
    dir: &Path,
    store: Store,
    vault: Credentials,
    document: gpmux::config::Document,
) -> Result<()> {
    let channels = Channels::new(vault, BTreeMap::new()).map_err(context("configure channels"))?;
    channels
        .seed_profiles(profiles)
        .await
        .map_err(context("store provider connections"))?;
    let logs = LogStore::new(store.clone(), storage(dir, "logs")?);
    let (writer, _) = LogWriter::spawn(logs.clone(), NonZeroUsize::MIN, 1, 1);
    let mut host = Host::new(store, Arc::new(MemoryCache::default()), Arc::new(channels));
    host.tokenizer_storage = Some(storage(dir, "tokenizers")?);
    // Nothing is logged here, but capture is refused without a log store.
    host.logs = Some(Logs {
        store: logs,
        writer,
        redactor: Redactor::default(),
        maintenance_interval_secs: NonZeroU64::new(300).unwrap(),
    });
    Manager::open(host, document)
        .await
        .map(drop)
        .map_err(context("the migrated configuration is not valid"))
}
