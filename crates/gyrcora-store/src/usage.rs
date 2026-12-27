use crate::{Result, Store, database, ledger::entity::unit};
use gyrcora_metering::{Metric, SocketUnit, Usage};
use gyrcora_observability::{Attempt, Identity, Timing};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// A physical HTTP call made inside a vendor operation. Keep this evidence
/// separate from the normalized usage used to settle the enclosing attempt.
/// URLs, headers and bodies are deliberately absent.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VendorExchange {
    pub method: String,
    pub dialect: Option<String>,
    pub status: Option<u16>,
    pub started_at_ms: i64,
    pub headers_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub response_bytes: u64,
    pub complete: bool,
    pub quantities: std::collections::BTreeMap<Metric, u64>,
    pub completeness: Option<gyrcora_metering::Completeness>,
}

/// The final usage of one upstream exchange, or of one unit on an upstream
/// WebSocket. It is kept with the cost of the ledger unit of the same ID and
/// does not depend on logs being enabled or kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UsageRecord {
    pub id: String,
    /// The log record of the exchange, or of the connection that carried it.
    pub upstream_id: String,
    /// The log record of the request it was made for.
    pub downstream_id: Option<String>,
    pub identity: Identity,
    pub provider: String,
    pub credential_id: String,
    pub operation: String,
    pub model: Option<String>,
    pub attempt: Option<Attempt>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub timing: Timing,
    pub unit: Option<SocketUnit>,
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchanges: Vec<VendorExchange>,
}

/// A trusted query may aggregate across accounts. A personal query must
/// explicitly exclude organization traffic, even for the same user.
#[derive(Debug, Default, Clone, Copy)]
pub enum UsageScope<'a> {
    #[default]
    All,
    Personal,
    Organization(&'a str),
}

/// Filters are combined. Records are returned with the latest end first.
#[derive(Debug, Clone, Copy)]
pub struct UsageQuery<'a> {
    pub upstream_id: Option<&'a str>,
    pub downstream_id: Option<&'a str>,
    pub tier: Option<&'a str>,
    pub user_id: Option<&'a str>,
    pub key_id: Option<&'a str>,
    pub scope: UsageScope<'a>,
    pub grant_id: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub credential_id: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub model: Option<&'a str>,
    /// Ended at or after this time.
    pub from_ms: Option<i64>,
    /// Ended before this time.
    pub until_ms: Option<i64>,
    /// `ended_at_ms` and `id` of the last record of the previous page.
    pub before: Option<(i64, &'a str)>,
    pub limit: u64,
}

impl Default for UsageQuery<'_> {
    fn default() -> Self {
        Self {
            upstream_id: None,
            downstream_id: None,
            tier: None,
            user_id: None,
            key_id: None,
            scope: UsageScope::All,
            grant_id: None,
            provider: None,
            credential_id: None,
            operation: None,
            model: None,
            from_ms: None,
            until_ms: None,
            before: None,
            limit: 100,
        }
    }
}

/// What is stored as JSON because no query filters by it. Quantities have a
/// column of their own.
#[derive(Serialize, Deserialize)]
struct Details<'a> {
    attempt: Cow<'a, Option<Attempt>>,
    timing: Cow<'a, Timing>,
    unit: Cow<'a, Option<SocketUnit>>,
    usage: Usage,
    #[serde(default, skip_serializing_if = "<[VendorExchange]>::is_empty")]
    exchanges: Cow<'a, [VendorExchange]>,
}

/// Put the usage into the row of its unit. The row must be locked.
pub(crate) fn project(row: &mut unit::Model, record: &UsageRecord) -> Result<()> {
    let mut usage = record.usage.clone();
    row.quantities = serde_json::to_string(&std::mem::take(&mut usage.quantities))?;
    row.usage = Some(serde_json::to_string(&Details {
        attempt: Cow::Borrowed(&record.attempt),
        timing: Cow::Borrowed(&record.timing),
        unit: Cow::Borrowed(&record.unit),
        usage,
        exchanges: Cow::Borrowed(&record.exchanges),
    })?);
    row.connection_id = (record.upstream_id != record.id).then(|| record.upstream_id.clone());
    row.finished_at_ms = Some(record.ended_at_ms);
    Ok(())
}

fn from_row(row: unit::Model) -> Result<UsageRecord> {
    let details: Details<'static> = serde_json::from_str(&row.usage.unwrap_or_default())?;
    Ok(UsageRecord {
        upstream_id: row.connection_id.unwrap_or_else(|| row.id.clone()),
        id: row.id,
        downstream_id: row.call_id,
        identity: Identity {
            user_id: row.user_id,
            key_id: row.key_id,
            organization_id: row.organization_id,
            grant_id: row.grant_id,
        },
        provider: row.provider,
        credential_id: row.credential_id,
        operation: row.operation,
        model: row.model,
        attempt: details.attempt.into_owned(),
        started_at_ms: row.opened_at_ms,
        ended_at_ms: row.finished_at_ms.unwrap_or(row.opened_at_ms),
        timing: details.timing.into_owned(),
        unit: details.unit.into_owned(),
        usage: Usage {
            quantities: serde_json::from_str(&row.quantities)?,
            ..details.usage
        },
        exchanges: details.exchanges.into_owned(),
    })
}

impl Store {
    pub async fn usage(&self, query: UsageQuery<'_>) -> Result<Vec<UsageRecord>> {
        let mut condition = Condition::all().add(unit::Column::Usage.is_not_null());
        condition = match query.scope {
            UsageScope::Organization(id) => condition.add(unit::Column::OrganizationId.eq(id)),
            UsageScope::Personal => condition.add(unit::Column::OrganizationId.is_null()),
            UsageScope::All => condition,
        };
        for (column, value) in [
            (unit::Column::GrantId, query.grant_id),
            (unit::Column::CallId, query.downstream_id),
            (unit::Column::UserId, query.user_id),
            (unit::Column::KeyId, query.key_id),
            (unit::Column::Provider, query.provider),
            (unit::Column::CredentialId, query.credential_id),
            (unit::Column::Operation, query.operation),
            (unit::Column::Model, query.model),
        ] {
            if let Some(value) = value {
                condition = condition.add(column.eq(value));
            }
        }
        if let Some(tier) = query.tier {
            use sea_orm::sea_query::{Expr, ExprTrait};
            let field = match self.db.get_database_backend() {
                sea_orm::DbBackend::Postgres => "usage::jsonb->'usage'->>'actual_service_tier'",
                _ => "json_extract(usage, '$.usage.actual_service_tier')",
            };
            condition = condition.add(Expr::cust(field).eq(tier));
        }
        if let Some(id) = query.upstream_id {
            condition = condition.add(
                Condition::any()
                    .add(unit::Column::Id.eq(id))
                    .add(unit::Column::ConnectionId.eq(id)),
            );
        }
        let time = unit::Column::FinishedAtMs;
        if let Some(from_ms) = query.from_ms {
            condition = condition.add(time.gte(from_ms));
        }
        if let Some(until_ms) = query.until_ms {
            condition = condition.add(time.lt(until_ms));
        }
        if let Some((ended_at_ms, id)) = query.before {
            condition = condition.add(
                Condition::any().add(time.lt(ended_at_ms)).add(
                    Condition::all()
                        .add(time.eq(ended_at_ms))
                        .add(unit::Column::Id.lt(id)),
                ),
            );
        }
        unit::Entity::find()
            .filter(condition)
            .order_by_desc(time)
            .order_by_desc(unit::Column::Id)
            .limit(query.limit)
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(from_row)
            .collect()
    }
}
