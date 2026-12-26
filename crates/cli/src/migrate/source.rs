//! Read-only access to a v4 database.
use super::{export, postgres, report::Report};
use crate::{Result, context, secrets};
use aes_gcm::{Aes256Gcm, KeyInit, aead::AeadInOut};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, FromQueryResult,
    Statement,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

/// The last v4 migration this code was written against.
const SCHEMA: &str = "m20261221_000001_public_base_url";

/// Atoms per unit in a v4 fixed-point column.
pub const ATOMS: i64 = 1_000_000_000;

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub public_base_url: Option<String>,
    pub max_attempts: i64,
    #[serde(default)]
    pub max_request_body_bytes: Option<i64>,
    #[serde(default)]
    pub max_upload_body_bytes: Option<i64>,
    #[serde(default)]
    pub max_response_body_bytes: Option<i64>,
    #[serde(default)]
    pub max_stream_event_bytes: Option<i64>,
    #[serde(default)]
    pub max_ws_frame_bytes: Option<i64>,
    pub request_timeout_ms: i64,
    pub stream_idle_timeout_ms: i64,
    pub enable_downstream_log: bool,
    pub enable_upstream_log: bool,
    #[serde(default)]
    pub enable_downstream_log_body: bool,
    #[serde(default)]
    pub enable_upstream_log_body: bool,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub trusted_proxies: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub cors_origins: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub allowed_headers: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub request_header_blacklist: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub response_header_blacklist: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub query_parameter_blacklist: Option<String>,
    #[serde(default)]
    pub disable_log_redaction: bool,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub oauth_client_allowlist: Option<String>,
    #[serde(default)]
    pub default_vocabulary_file_id: Option<String>,
    #[serde(default = "enabled")]
    pub enable_tokenizer_vocabs: bool,
    /// An export only tells whether there is one.
    #[serde(skip)]
    pub tokenizer_auth_token: Option<Vec<u8>>,
    #[serde(default)]
    pub instance_name: Option<String>,
    #[serde(default)]
    pub footer_text: Option<String>,
    #[serde(default)]
    pub footer_url: Option<String>,
    pub retention_days: Option<i64>,
    pub usage_retention_days: Option<i64>,
    pub connection_profile_id: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub proxy: Option<String>,
}

fn enabled() -> bool {
    true
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub backend: String,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub emulation: Option<String>,
    pub gzip: bool,
    pub brotli: bool,
    pub deflate: bool,
    pub zstd: bool,
    pub redirect_max_hops: u32,
    pub retry: String,
    pub connect_timeout_ms: u32,
    pub pool_idle_timeout_ms: u32,
    pub pool_max_idle_per_host: u32,
}

#[derive(FromQueryResult)]
pub struct User {
    pub id: String,
    pub name: String,
    pub password_hash: Option<String>,
    pub role: String,
    pub enabled: bool,
    pub oauth_client_allowlist: Option<String>,
}

#[derive(FromQueryResult)]
pub struct Organization {
    pub id: String,
    pub name: String,
    pub oauth_client_allowlist: Option<String>,
}

#[derive(FromQueryResult)]
pub struct Team {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub oauth_client_allowlist: Option<String>,
}

#[derive(FromQueryResult)]
pub struct Member {
    pub owner_id: String,
    pub user_id: String,
    pub role: String,
}

#[derive(FromQueryResult)]
pub struct OAuthClient {
    pub id: String,
    pub name: String,
    pub redirect_uris: String,
    pub enabled: bool,
    pub deleted_at_ms: Option<i64>,
}

#[derive(FromQueryResult)]
pub struct ApiKey {
    pub id: String,
    pub user_id: String,
    pub organization_id: Option<String>,
    pub team_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub key_hash: String,
    pub prefix: String,
    pub secret: Option<Vec<u8>>,
    pub expires_at_ms: Option<i64>,
    pub enabled: bool,
    pub management: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub channel: String,
    pub base_url: Option<String>,
    pub connection_profile_id: Option<String>,
    pub request_timeout_ms: Option<i64>,
    pub stream_idle_timeout_ms: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub proxy: Option<String>,
    #[serde(deserialize_with = "export::json")]
    pub config: String,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    pub id: String,
    pub provider_id: String,
    pub organization_id: Option<String>,
    pub team_id: Option<String>,
    pub user_id: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    pub auth_kind: String,
    /// Sealed. Empty if a configuration export left it out.
    #[serde(default, deserialize_with = "export::secret")]
    pub secret: Vec<u8>,
    pub connection_profile_id: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub proxy: Option<String>,
    #[serde(deserialize_with = "export::json")]
    pub metadata: String,
    pub expires_at_ms: Option<i64>,
    pub status: String,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModel {
    pub provider_id: String,
    pub upstream_name: String,
    #[serde(deserialize_with = "export::json")]
    pub metadata: String,
    pub enabled: bool,
}

/// One period of an upstream allowance.
#[derive(FromQueryResult)]
pub struct CredentialCycle {
    pub id: String,
    pub credential_id: String,
    pub window_id: String,
    pub dimension_id: Option<String>,
    pub scope: String,
    pub starts_at_ms: i64,
    pub ends_at_ms: Option<i64>,
    pub closed_at_ms: Option<i64>,
    pub boundary: String,
    pub opened_by: String,
    pub cost_usd: i64,
    pub sample_used_percent: Option<i64>,
    pub sample_at_ms: Option<i64>,
}

/// A model that served requests, whether or not it was listed.
#[derive(FromQueryResult)]
pub struct UsedModel {
    pub provider_id: String,
    pub model: String,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub id: String,
    pub name: String,
    pub strategy: String,
    pub session_affinity: bool,
    pub max_attempts: i64,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteMember {
    pub route_id: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub tier: i64,
    pub weight: i64,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationRule {
    pub provider_id: String,
    pub operation: String,
    pub action: String,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub target: Option<String>,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationEndpoint {
    pub provider_id: String,
    pub operation: String,
    pub dialect: String,
    pub transport: String,
    pub url: String,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteRuleSet {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteRule {
    pub id: String,
    pub rule_set_id: String,
    pub phase: String,
    pub action: String,
    pub target: String,
    pub target_name: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub paths: Option<String>,
    pub pattern: String,
    pub replacement: String,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub filter_operation_keys: Option<String>,
    pub filter_model_pattern: Option<String>,
    pub filter_header_pattern: Option<String>,
    pub filter_event_pattern: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub filter_body: Option<String>,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub filter_header: Option<String>,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRuleSet {
    pub provider_id: String,
    pub rule_set_id: String,
    pub enabled: bool,
}

#[derive(FromQueryResult)]
pub struct Permission {
    pub id: String,
    pub user_id: Option<String>,
    pub api_key_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_pattern: String,
    pub operation: Option<String>,
    pub action: String,
}

#[derive(FromQueryResult)]
pub struct RateLimit {
    pub id: String,
    pub user_id: Option<String>,
    pub api_key_id: Option<String>,
    pub metric: String,
    pub limit_value: i64,
    pub period_seconds: i64,
    pub model_pattern: Option<String>,
    pub scope: String,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub id: String,
    pub owner_kind: String,
    pub owner_id: String,
    pub window_key: String,
    pub metric: String,
    #[serde(deserialize_with = "export::decimal")]
    pub limit_value: i64,
    pub period: String,
    pub period_seconds: Option<i64>,
    pub anchor_at_ms: Option<i64>,
    pub model_pattern: Option<String>,
    pub enabled: bool,
}

#[derive(FromQueryResult)]
pub struct QuotaWindow {
    pub quota_id: String,
    pub starts_at_ms: i64,
    pub ends_at_ms: Option<i64>,
    pub used: i64,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceRule {
    pub id: String,
    pub provider_id: Option<String>,
    pub model_pattern: String,
    pub operation: Option<String>,
    pub currency: String,
    pub enabled: bool,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceRate {
    pub price_rule_id: String,
    pub metric: String,
    #[serde(deserialize_with = "export::decimal")]
    pub unit_quantity: i64,
    #[serde(deserialize_with = "export::decimal")]
    pub value: i64,
    #[serde(default, deserialize_with = "export::optional_json")]
    pub conditions: Option<String>,
}

#[derive(FromQueryResult, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceTier {
    pub price_rule_id: String,
    pub service_tier: Option<String>,
    pub min_prompt_tokens: i64,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub multiplier: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub input_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub output_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub cache_read_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::cache_prices")]
    pub cache_creation_per_million: Option<String>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub reasoning_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub image_input_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub image_output_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub audio_input_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub cached_audio_input_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub audio_output_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub video_input_per_million: Option<i64>,
    #[serde(default, deserialize_with = "export::optional_decimal")]
    pub video_per_million: Option<i64>,
}

#[derive(FromQueryResult)]
pub struct Usage {
    pub user_id: Option<String>,
    pub started_at_ms: i64,
    pub request_id: String,
    pub api_key_id: Option<String>,
    pub model: String,
    pub operation: String,
    pub provider_id: Option<String>,
    pub credential_id: Option<String>,
    pub attempt_id: Option<String>,
    pub attempt_ordinal: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cached_input_tokens: Option<i64>,
    pub cache_creation: Option<String>,
    pub reasoning_tokens: Option<i64>,
    pub image_input_tokens: Option<i64>,
    pub image_output_tokens: Option<i64>,
    pub image_outputs: Option<i64>,
    pub audio_input_tokens: Option<i64>,
    pub cached_audio_input_tokens: Option<i64>,
    pub audio_output_tokens: Option<i64>,
    pub audio_seconds: Option<i64>,
    pub audio_characters: Option<i64>,
    pub video_input_tokens: Option<i64>,
    pub video_tokens: Option<i64>,
    pub video_seconds: Option<i64>,
    pub video_outputs: Option<i64>,
    pub search_units: Option<i64>,
    pub web_searches: Option<i64>,
    pub web_fetches: Option<i64>,
    pub file_searches: Option<i64>,
    pub code_interpreter_sessions: Option<i64>,
    pub tool_calls: Option<i64>,
    pub requests: Option<i64>,
    pub state: Option<String>,
    pub completeness: Option<String>,
    pub actual_service_tier: Option<String>,
    pub response_model: Option<String>,
    pub cost: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub duration_ms: Option<i64>,
    pub ttft_ms: Option<i64>,
}

#[derive(FromQueryResult)]
pub struct Totals {
    pub records: i64,
    pub unknown: i64,
    pub nanos: i64,
}

#[derive(FromQueryResult)]
struct Name {
    name: String,
}

#[derive(FromQueryResult)]
struct Count {
    n: i64,
}

/// The v4 master key, if there is one.
pub struct MasterKey(Option<[u8; 32]>);

impl MasterKey {
    /// v4 took 64 hexadecimal digits or 32 bytes in any base64 alphabet.
    pub fn from_env() -> Result<Self> {
        let text = env::var("GPROXY_MASTER_KEY").unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            return Ok(Self(None));
        }
        let key = hex(text).or_else(|| {
            [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
                .iter()
                .find_map(|alphabet| alphabet.decode(text).ok())?
                .try_into()
                .ok()
        });
        key.map(|key| Self(Some(key)))
            .ok_or_else(|| "GPROXY_MASTER_KEY must be 32 bytes in hexadecimal or base64".into())
    }

    /// Open a v4 envelope. `id` is the row it belongs to.
    pub fn unseal(&self, id: &str, sealed: &[u8]) -> Result<Value> {
        let plain = match sealed.split_first() {
            Some((0, json)) => json.to_vec(),
            Some((1, body)) => {
                let key = self
                    .0
                    .as_ref()
                    .ok_or("the v4 secrets are encrypted: set GPROXY_MASTER_KEY")?;
                open(key, id, body).ok_or_else(|| {
                    format!("GPROXY_MASTER_KEY does not decrypt the secret of {id:?}")
                })?
            }
            _ => return Err(format!("the secret of {id:?} has an unknown format").into()),
        };
        // The parser would quote the secret.
        serde_json::from_slice(&plain)
            .map_err(|_| format!("the secret of {id:?} is not valid JSON").into())
    }
}

pub fn hex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

pub struct Source {
    db: DatabaseConnection,
    /// Rows per table, if the copy does not have them all.
    counts: Option<BTreeMap<String, u64>>,
    copy: Option<PathBuf>,
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

async fn connect(url: &str) -> Result<DatabaseConnection> {
    let mut options = ConnectOptions::new(url);
    options.max_connections(1).sqlx_logging(false);
    Database::connect(options)
        .await
        .map_err(context("open the v4 database"))
}

pub fn sqlite_path(path: &Path) -> Result<String> {
    let path = std::path::absolute(path).map_err(context("resolve path"))?;
    let text = path.to_str().ok_or("paths must be valid UTF-8")?;
    if text.contains(['?', '#', '%']) {
        return Err("paths must not contain '?', '#' or '%'".into());
    }
    Ok(format!("sqlite://{text}"))
}

impl Source {
    /// Open a database file or a `postgres://` URL. What cannot be read in place
    /// is first copied to `dir`.
    pub async fn open(from: &str, dir: &Path) -> Result<Self> {
        let copy = dir.join("v4.db");
        if postgres::is_url(from) {
            secrets::create(&copy).map_err(context("copy the v4 database"))?;
            let db = connect(&sqlite_path(&copy)?).await?;
            let counts = postgres::copy(from, &db).await?;
            return Ok(Self {
                db,
                counts: Some(counts),
                copy: Some(copy),
            });
        }
        // An immutable open ignores the write-ahead log, which would lose rows.
        let path = Path::new(from);
        let wal = beside(path, "-wal");
        if !fs::metadata(&wal).is_ok_and(|file| file.len() > 0) {
            let url = format!("{}?mode=ro&immutable=true", sqlite_path(path)?);
            return Ok(Self {
                db: connect(&url).await?,
                counts: None,
                copy: None,
            });
        }
        for (from, to) in [(path, copy.clone()), (&wal, beside(&copy, "-wal"))] {
            let mut file = secrets::create(&to).map_err(context("copy the v4 database"))?;
            fs::File::open(from)
                .and_then(|mut from| std::io::copy(&mut from, &mut file))
                .map_err(context("copy the v4 database"))?;
        }
        let source = Self {
            db: connect(&sqlite_path(&copy)?).await?,
            counts: None,
            copy: Some(copy),
        };
        let check: Name = source
            .one("SELECT quick_check AS name FROM pragma_quick_check LIMIT 1")
            .await?;
        if check.name != "ok" {
            return Err("the v4 database changed while it was read: stop gproxy first".into());
        }
        Ok(source)
    }

    pub async fn all<T: FromQueryResult>(&self, sql: &str) -> Result<Vec<T>> {
        T::find_by_statement(Statement::from_string(DbBackend::Sqlite, sql))
            .all(&self.db)
            .await
            .map_err(|error| {
                format!(
                    "cannot read the v4 database, start the latest v4 release once on \
                     the copy to upgrade its schema: {error}"
                )
                .into()
            })
    }

    pub async fn one<T: FromQueryResult>(&self, sql: &str) -> Result<T> {
        let row = self.all(sql).await?.pop();
        row.ok_or_else(|| "the v4 database is incomplete".into())
    }

    /// Records after this request ID, in its order.
    pub async fn usage(&self, after: &str) -> Result<Vec<Usage>> {
        Usage::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT * FROM usage_records WHERE request_id > ? ORDER BY request_id LIMIT 500",
            [after.into()],
        ))
        .all(&self.db)
        .await
        .map_err(context("read usage_records"))
    }

    /// Count every table, so that nothing is left out of the report.
    pub async fn count(&self, report: &mut Report) -> Result<()> {
        let applied: Vec<Name> = self
            .all("SELECT version AS name FROM seaql_migrations ORDER BY version")
            .await?;
        match applied.last() {
            Some(last) if last.name.as_str() < SCHEMA => {
                return Err(
                    "the v4 schema is too old: start the latest v4 release once on \
                     the copy, then migrate"
                        .into(),
                );
            }
            Some(last) if last.name != SCHEMA => report.warn(format!(
                "the v4 schema is newer than expected ({}), fields added since are not read",
                last.name
            )),
            Some(_) => {}
            None => return Err("not a v4 database".into()),
        }
        if let Some(counts) = &self.counts {
            for (name, rows) in counts {
                if name != "seaql_migrations" {
                    report.table(name).rows = *rows;
                }
            }
            return Ok(());
        }
        let tables: Vec<Name> = self
            .all(
                "SELECT name FROM sqlite_master WHERE type = 'table' \
                 AND name NOT LIKE 'sqlite_%' AND name <> 'seaql_migrations' ORDER BY name",
            )
            .await?;
        for Name { name } in tables {
            let quoted = name.replace('"', "\"\"");
            let count: Count = self
                .one(&format!("SELECT COUNT(*) AS n FROM \"{quoted}\""))
                .await?;
            report.table(&name).rows = count.n as u64;
        }
        Ok(())
    }

    pub async fn close(self) -> Result<()> {
        self.db
            .close()
            .await
            .map_err(context("close v4 database"))?;
        for suffix in ["", "-wal", "-shm"] {
            if let Some(copy) = &self.copy {
                match fs::remove_file(beside(copy, suffix)) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(context("remove the copy of the v4 database")(error));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

/// `payload nonce | key nonce | wrapped key length | wrapped key | payload`
fn open(master: &[u8; 32], id: &str, body: &[u8]) -> Option<Vec<u8>> {
    let (payload_nonce, body) = body.split_first_chunk::<12>()?;
    let (key_nonce, body) = body.split_first_chunk::<12>()?;
    let (length, body) = body.split_first_chunk::<2>()?;
    let (wrapped, payload) = body.split_at_checked(u16::from_be_bytes(*length).into())?;
    let decrypt = |key: &[u8], nonce: &[u8; 12], purpose: &str, sealed: &[u8]| {
        let (body, tag) = sealed.split_last_chunk::<16>()?;
        let mut plain = body.to_vec();
        let aad = format!("gproxy:v4:credential:v1:{purpose}:{id}");
        Aes256Gcm::new_from_slice(key)
            .ok()?
            .decrypt_inout_detached(
                nonce.into(),
                aad.as_bytes(),
                plain.as_mut_slice().into(),
                tag.into(),
            )
            .ok()?;
        Some(plain)
    };
    let key = decrypt(master, key_nonce, "wrapped-dek", wrapped)?;
    decrypt(&key, payload_nonce, "payload", payload)
}

pub async fn execute(db: &DatabaseConnection, statement: Statement) -> Result<()> {
    db.execute_raw(statement)
        .await
        .map(drop)
        .map_err(context("write the new database"))
}
