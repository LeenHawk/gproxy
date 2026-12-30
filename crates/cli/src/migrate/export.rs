//! The JSON document of `gproxy export` in v4.
//!
//! Its rows are those of the database with other spellings: camel case names,
//! decimals as text and JSON columns as JSON. The functions at the end undo
//! that while `source` rows are read.
use super::{
    document::Data,
    report::Report,
    source::{ATOMS, Credential, Settings},
};
use crate::{Result, context};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Deserializer, de::DeserializeOwned, de::Error};
use serde_json::{Map, Value, json};
use std::{fs::File, io::Read, path::Path};

/// `EXPORT_FORMAT_VERSION` of v4.
const FORMAT: u64 = 6;

const MISSING: &[&str] = &[
    "users, organizations, teams, members, passwords and API keys: only the new user \"admin\" \
     exists, with the key in api.key",
    "permissions: only \"admin\" may call until you add some",
    "rate limits of users and keys",
    "usage records, and what budgets have already spent: every budget starts at zero",
    "names of models that were used without being listed: v5 only serves listed models",
    "OAuth clients and grants, allowance history, files, tokenizer vocabularies, the access token \
     for vocabulary downloads, captures and audit events",
];

pub fn is_database(path: &Path) -> Result<bool> {
    let mut start = Vec::new();
    File::open(path)
        .and_then(|file| file.take(16).read_to_end(&mut start))
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    Ok(start == b"SQLite format 3\0")
}

/// The configuration, with a report entry for every section of the document.
pub fn read(path: &Path, report: &mut Report) -> Result<Data> {
    let text = std::fs::read(path).map_err(context("read the v4 export"))?;
    let mut document: Value = serde_json::from_slice(&text)
        .map_err(context("--from is neither a v4 database nor JSON"))?;
    match document["formatVersion"].as_u64() {
        Some(FORMAT) => {}
        Some(other) => {
            return Err(format!(
                "the v4 export has format {other}, not {FORMAT}: export again with the latest v4 \
                 release"
            )
            .into());
        }
        None => return Err("--from is not a v4 configuration export".into()),
    }
    let Value::Object(mut sections) = document["data"].take() else {
        return Err("the v4 export has no data".into());
    };
    report.source = "v4 configuration export";
    report.not_in_source = MISSING;
    for (name, rows) in &sections {
        report.table(&table(name)).rows = match rows {
            Value::Array(rows) => rows.len() as u64,
            Value::Null => 0,
            _ => 1,
        };
    }

    let sections = &mut sections;
    let data = Data {
        settings: settings(sections)?,
        connection_profiles: rows(sections, "connectionProfiles", id)?,
        providers: rows(sections, "providers", |row| text_of(row, "name"))?,
        credentials: rows(sections, "credentials", id)?,
        provider_models: rows(sections, "providerModels", id)?,
        used_models: Vec::new(),
        routes: rows(sections, "routes", |row| text_of(row, "name"))?,
        route_members: rows(sections, "routeMembers", |row| {
            let weight = row["weight"].as_i64().map(|weight| -weight);
            (row["tier"].as_i64(), weight, id(row))
        })?,
        operation_rules: rows(sections, "operationRules", id)?,
        operation_endpoints: rows(sections, "operationEndpoints", id)?,
        rewrite_rule_sets: rows(sections, "rewriteRuleSets", |row| text_of(row, "name"))?,
        rewrite_rules: rows(sections, "rewriteRules", sorted)?,
        provider_rule_sets: rows(sections, "providerRewriteRuleSets", sorted)?,
        permissions: Vec::new(),
        rate_limits: Vec::new(),
        quotas: rows(sections, "quotas", id)?,
        price_rules: rows(sections, "priceRules", |row| {
            (row["providerId"].is_null(), prioritized(row))
        })?,
        price_rates: rows(sections, "priceRates", prioritized)?,
        price_tiers: rows(sections, "priceTiers", prioritized)?,
    };
    owners(&data, report);
    Ok(data)
}

/// Owners do not travel, but whatever they own must not become public.
fn owners(data: &Data, report: &mut Report) {
    for credential in &data.credentials {
        let Credential {
            user_id,
            team_id,
            organization_id,
            ..
        } = credential;
        let (kind, owner, reach) = match (user_id, team_id, organization_id) {
            (Some(id), ..) => ("user", id, "that ID only"),
            (_, Some(id), _) => ("team", id, "nobody"),
            (.., Some(id)) => ("organization", id, "that ID only"),
            _ => continue,
        };
        report.warn(format!(
            "credential {}: belonged to {kind} {owner}, which is not in the export. It is \
             visible to {reach}, change its owner or accounting.rules.visibility to share it",
            credential.id
        ));
    }
    for quota in &data.quotas {
        if quota.enabled && matches!(quota.owner_kind.trim(), "user" | "org") {
            report.warn(format!(
                "quota {}: applies to {} {}, which is not in the export and has to be created \
                 with this ID",
                quota.id, quota.owner_kind, quota.owner_id
            ));
        }
    }
}

/// The name of the database table with the same rows.
fn table(section: &str) -> String {
    let mut name = String::new();
    for c in section.chars() {
        if c.is_ascii_uppercase() {
            name.push('_');
        }
        name.push(c.to_ascii_lowercase());
    }
    name
}

/// The groups have no field name in common.
fn settings(sections: &mut Map<String, Value>) -> Result<Settings> {
    let mut settings = sections.remove("settings").unwrap_or_default();
    let mut all = Map::new();
    for group in ["instance", "logging"] {
        if let Value::Object(fields) = settings[group].take() {
            all.extend(fields);
        }
    }
    parse("settings", Value::Object(all))
}

/// Rows in the order in which they are read from a database.
fn rows<T: DeserializeOwned, K: Ord>(
    sections: &mut Map<String, Value>,
    name: &str,
    order: impl Fn(&Value) -> K,
) -> Result<Vec<T>> {
    let mut rows = match sections.remove(name) {
        Some(Value::Array(rows)) => rows,
        None => Vec::new(),
        Some(_) => return Err(format!("{name} of the v4 export is not a list").into()),
    };
    rows.sort_by_cached_key(order);
    rows.into_iter().map(|row| parse(name, row)).collect()
}

fn parse<T: DeserializeOwned>(name: &str, value: Value) -> Result<T> {
    let row = id(&value).unwrap_or_default();
    serde_json::from_value(value)
        .map_err(|error| format!("cannot read {name} {row} of the v4 export: {error}").into())
}

fn text_of(row: &Value, field: &str) -> Option<String> {
    row[field].as_str().map(str::to_owned)
}

fn id(row: &Value) -> Option<String> {
    text_of(row, "id")
}

fn prioritized(row: &Value) -> (Option<i64>, Option<String>) {
    (row["priority"].as_i64(), id(row))
}

fn sorted(row: &Value) -> (Option<i64>, Option<String>) {
    (row["sortOrder"].as_i64(), id(row))
}

pub fn json<'de, D: Deserializer<'de>>(input: D) -> std::result::Result<String, D::Error> {
    Value::deserialize(input).map(|value| value.to_string())
}

pub fn optional_json<'de, D: Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    let value = Option::<Value>::deserialize(input)?;
    Ok(value.map(|value| value.to_string()))
}

/// Errors must not quote the secret.
pub fn secret<'de, D: Deserializer<'de>>(input: D) -> std::result::Result<Vec<u8>, D::Error> {
    let sealed = Value::deserialize(input)?;
    if sealed.is_null() {
        return Ok(Vec::new());
    }
    let bytes = sealed["bytes"].as_str();
    bytes
        .and_then(|bytes| BASE64_STANDARD.decode(bytes).ok())
        .ok_or_else(|| D::Error::custom("malformed secret"))
}

pub fn decimal<'de, D: Deserializer<'de>>(input: D) -> std::result::Result<i64, D::Error> {
    let text = String::deserialize(input)?;
    atoms(&text).ok_or_else(|| D::Error::custom("malformed decimal"))
}

pub fn optional_decimal<'de, D: Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<i64>, D::Error> {
    let text = Option::<String>::deserialize(input)?;
    text.map(|text| atoms(&text).ok_or_else(|| D::Error::custom("malformed decimal")))
        .transpose()
}

/// Exact, with at most nine decimal places.
fn atoms(text: &str) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !plain(whole) || !plain(fraction) || fraction.len() > 9 {
        return None;
    }
    let whole = whole.parse::<i128>().ok()?;
    let fraction = format!("{fraction:0<9}").parse::<i128>().ok()?;
    let atoms = whole.checked_mul(ATOMS.into())? + fraction;
    i64::try_from(if negative { -atoms } else { atoms }).ok()
}

pub fn cache_prices<'de, D: Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    let entries = Vec::<Value>::deserialize(input)?;
    let entries: Vec<_> = entries
        .iter()
        .map(|entry| json!({"ttl_seconds": entry["ttlSeconds"], "price": entry["price"]}))
        .collect();
    Ok((!entries.is_empty()).then(|| Value::from(entries).to_string()))
}
