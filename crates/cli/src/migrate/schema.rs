//! Brings a copy of an older v4 database to the schema of the last v4 release.
use crate::{Result, context};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use std::collections::BTreeSet;

/// The last v4 migration this code was written against.
pub const LATEST: &str = "m20261221_000001_public_base_url";

/// What v4 migrations did to rows. New columns alone are not listed.
const ROWS: [(&str, &str); 3] = [
    (
        "m20261020_000001_retire_guardian",
        r#"
DELETE FROM operation_endpoints WHERE operation IN ('guardian_review', 'guardian_classify');
DELETE FROM operation_rules WHERE operation IN ('guardian_review', 'guardian_classify');
DELETE FROM permissions WHERE operation IN ('guardian_review', 'guardian_classify');
DELETE FROM price_rules WHERE operation IN ('guardian_review', 'guardian_classify');
UPDATE operation_rules SET target = (
    SELECT json_group_object(key, CASE
        WHEN json_extract(value, '$.target.operation') IN ('guardian_review', 'guardian_classify')
        THEN json('{"implementation":"unsupported"}') ELSE json(value) END)
    FROM json_each(operation_rules.target))
WHERE action = 'routing' AND target LIKE '%"guardian_%' AND json_type(target) = 'object';
UPDATE rewrite_rules SET filter_operation_keys = (
    SELECT json_group_array(json(value)) FROM json_each(rewrite_rules.filter_operation_keys)
    WHERE json_extract(value, '$.operation') NOT IN ('guardian_review', 'guardian_classify')),
    enabled = enabled AND EXISTS (
    SELECT 1 FROM json_each(rewrite_rules.filter_operation_keys)
    WHERE json_extract(value, '$.operation') NOT IN ('guardian_review', 'guardian_classify'))
WHERE filter_operation_keys LIKE '%"guardian_%';
"#,
    ),
    (
        "m20261021_000001_cache_retention",
        r#"
UPDATE price_tiers SET cache_creation_per_million = (
    SELECT json_group_array(json_object('ttl_seconds', ttl, 'price',
        printf('%d.%09d', price / 1000000000, price % 1000000000)))
    FROM (SELECT 300 AS ttl, cache_creation_5m_per_million AS price
          UNION ALL SELECT NULL, cache_creation_30m_per_million
          UNION ALL SELECT 3600, cache_creation_1h_per_million)
    WHERE price IS NOT NULL)
WHERE cache_creation_per_million IS NULL
  AND COALESCE(cache_creation_5m_per_million, cache_creation_30m_per_million,
               cache_creation_1h_per_million) IS NOT NULL;
UPDATE price_rates SET conditions = json_set(COALESCE(conditions, '{}'), '$.ttl_seconds',
    CASE metric WHEN 'cache_creation_5m_tokens' THEN 300 ELSE 3600 END)
WHERE metric IN ('cache_creation_5m_tokens', 'cache_creation_1h_tokens');
UPDATE price_rates SET metric = 'cache_creation_tokens'
WHERE metric IN ('cache_creation_5m_tokens', 'cache_creation_30m_tokens',
                 'cache_creation_1h_tokens');
"#,
    ),
    (
        "m20261030_000001_dialect_rule_operations",
        r#"
UPDATE rewrite_rules SET filter_operation_keys = (
    SELECT json_group_array(json_object('operation', operation, 'dialect', dialect))
    FROM (SELECT json_extract(rewrite_rules.replacement, '$.dialect') AS dialect), (
          SELECT 'generate_content' AS operation UNION ALL SELECT 'stream_generate_content'
          UNION ALL SELECT 'count_tokens')
    WHERE operation <> 'count_tokens' OR dialect IN ('openai', 'claude'))
WHERE action IN ('system_text', 'cache_breakpoint') AND filter_operation_keys IS NULL
  AND json_valid(replacement)
  AND json_type(CASE WHEN json_valid(replacement) THEN replacement END, '$.dialect') = 'text';
"#,
    ),
];

async fn rows(db: &DatabaseConnection, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
    let rows = db
        .query_all_raw(Statement::from_string(DbBackend::Sqlite, sql))
        .await
        .map_err(context("read the v4 schema"))?;
    let text = |row: &sea_orm::QueryResult| {
        let columns = row.column_names().len();
        (0..columns)
            .map(|i| {
                row.try_get_by_index(i)
                    .map_err(context("read the v4 schema"))
            })
            .collect()
    };
    rows.iter().map(text).collect()
}

async fn execute(db: &DatabaseConnection, sql: &str) -> Result<()> {
    db.execute_unprepared(sql)
        .await
        .map_err(context("complete the copy of the v4 database"))?;
    Ok(())
}

async fn applied(db: &DatabaseConnection) -> Result<BTreeSet<String>> {
    let names = rows(db, "SELECT version FROM seaql_migrations").await?;
    Ok(names.into_iter().flatten().flatten().collect())
}

pub async fn is_current(db: &DatabaseConnection) -> Result<bool> {
    let applied = applied(db).await?;
    Ok(applied.is_empty() || applied.last().is_some_and(|last| last.as_str() >= LATEST))
}

/// Adds the tables and columns that are missing, then changes rows as v4 did.
pub async fn complete(db: &DatabaseConnection) -> Result<()> {
    if is_current(db).await? {
        return Ok(());
    }
    let applied = applied(db).await?;
    execute(db, "ATTACH ':memory:' AS latest").await?;
    execute(db, include_str!("v4.sql")).await?;
    let missing = rows(
        db,
        "SELECT 'CREATE TABLE main.' || name || substr(sql, instr(sql, '(')) \
         FROM latest.sqlite_master WHERE name NOT IN (SELECT name FROM main.sqlite_master) \
         UNION ALL \
         SELECT 'ALTER TABLE main.' || t.name || ' ADD COLUMN ' || c.name || ' ' || c.type \
             || CASE WHEN c.\"notnull\" THEN ' NOT NULL' ELSE '' END \
             || COALESCE(' DEFAULT ' || c.dflt_value, '') \
         FROM latest.sqlite_master t, pragma_table_info(t.name, 'latest') c \
         WHERE t.name IN (SELECT name FROM main.sqlite_master) \
           AND c.name NOT IN (SELECT name FROM pragma_table_info(t.name, 'main'))",
    )
    .await?;
    for sql in missing.into_iter().flatten().flatten() {
        execute(db, &sql).await?;
    }
    for (name, sql) in ROWS {
        if !applied.contains(name) {
            execute(db, sql).await?;
        }
    }
    execute(db, "DETACH latest").await
}
