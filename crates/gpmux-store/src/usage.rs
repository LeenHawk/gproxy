use crate::{Error, Result, Store, database, insert_new};
use gpmux_metering::{Metric, SocketUnit, Usage};
use gpmux_observability::{Attempt, Identity, Timing};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    QuerySelect, QueryTrait, Statement,
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::HashMap};

const BATCH: u64 = 1000;

/// Links go with their record.
const PRUNE: &str = "
DELETE FROM gpmux_usage WHERE id IN (
    SELECT id FROM gpmux_usage
    WHERE ended_at_ms < $1
    LIMIT $2)";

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
    pub completeness: Option<gpmux_metering::Completeness>,
}

/// The final usage of one upstream exchange, or of one unit on an upstream
/// WebSocket. It does not depend on logs being enabled or kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UsageRecord {
    /// Chosen by the host and the same when a save is retried.
    pub id: String,
    pub upstream_id: String,
    /// A set. Queries return it sorted.
    pub downstream_ids: Vec<String>,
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

impl UsageRecord {
    pub fn ttft_ms(&self) -> Option<u64> {
        self.timing.ttft_ms(self.started_at_ms)
    }
    pub fn output_tokens_per_second(&self) -> Option<f64> {
        self.timing
            .tokens_per_second(*self.usage.quantities.get(&Metric::OutputTokens)?)
    }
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

/// What is stored as JSON because no query filters by it.
#[derive(Serialize, Deserialize)]
struct Details<'a> {
    attempt: Cow<'a, Option<Attempt>>,
    timing: Cow<'a, Timing>,
    unit: Cow<'a, Option<SocketUnit>>,
    usage: Cow<'a, Usage>,
    #[serde(default, skip_serializing_if = "<[VendorExchange]>::is_empty")]
    exchanges: Cow<'a, [VendorExchange]>,
}

fn to_row(record: &UsageRecord) -> Result<entry::Model> {
    Ok(entry::Model {
        id: record.id.clone(),
        upstream_id: record.upstream_id.clone(),
        user_id: record.identity.user_id.clone(),
        key_id: record.identity.key_id.clone(),
        organization_id: record.identity.organization_id.clone(),
        grant_id: record.identity.grant_id.clone(),
        provider: record.provider.clone(),
        credential_id: record.credential_id.clone(),
        operation: record.operation.clone(),
        model: record.model.clone(),
        started_at_ms: record.started_at_ms,
        ended_at_ms: record.ended_at_ms,
        data: serde_json::to_string(&Details {
            attempt: Cow::Borrowed(&record.attempt),
            timing: Cow::Borrowed(&record.timing),
            unit: Cow::Borrowed(&record.unit),
            usage: Cow::Borrowed(&record.usage),
            exchanges: Cow::Borrowed(&record.exchanges),
        })?,
    })
}

fn from_row(row: entry::Model, downstream_ids: Vec<String>) -> Result<UsageRecord> {
    let details: Details<'static> = serde_json::from_str(&row.data)?;
    Ok(UsageRecord {
        id: row.id,
        upstream_id: row.upstream_id,
        downstream_ids,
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
        started_at_ms: row.started_at_ms,
        ended_at_ms: row.ended_at_ms,
        timing: details.timing.into_owned(),
        unit: details.unit.into_owned(),
        usage: details.usage.into_owned(),
        exchanges: details.exchanges.into_owned(),
    })
}

pub(crate) async fn save_in(
    tx: &sea_orm::DatabaseTransaction,
    record: &UsageRecord,
) -> Result<bool> {
    let inserted = insert_new(tx, to_row(record)?).await?;
    if !inserted {
        let stored = entry::Entity::find_by_id(record.id.as_str())
            .one(tx)
            .await
            .map_err(database)?;
        if stored != Some(to_row(record)?) {
            return Err(Error::Conflict);
        }
    }
    link_record(tx, record).await?;
    Ok(inserted)
}

// Called with the ledger unit locked and only after winning revision ordering.
pub(crate) async fn project(tx: &sea_orm::DatabaseTransaction, record: &UsageRecord) -> Result<()> {
    use sea_orm::sea_query::OnConflict;
    entry::Entity::insert(to_row(record)?.into_active_model())
        .on_conflict(
            OnConflict::column(entry::Column::Id)
                .update_columns([
                    entry::Column::Data,
                    entry::Column::EndedAtMs,
                    entry::Column::Model,
                ])
                .to_owned(),
        )
        .exec_without_returning(tx)
        .await
        .map_err(database)?;
    link_record(tx, record).await
}

async fn link_record(tx: &sea_orm::DatabaseTransaction, record: &UsageRecord) -> Result<()> {
    if !record.downstream_ids.is_empty() {
        let links = record.downstream_ids.iter().map(|downstream_id| {
            link::Model {
                usage_id: record.id.clone(),
                downstream_id: downstream_id.clone(),
            }
            .into_active_model()
        });
        link::Entity::insert_many(links)
            .on_conflict_do_nothing()
            .exec_without_returning(tx)
            .await
            .map_err(database)?;
    }
    Ok(())
}

impl Store {
    /// Save a final record with its links in one transaction. Returns false if
    /// it was already stored; links that are new are still added. Fails with
    /// [`Error::Conflict`], changing nothing, if the ID holds another record.
    pub async fn save_usage(&self, record: &UsageRecord) -> Result<bool> {
        let tx = self.begin().await?;
        let inserted = save_in(&tx, record).await?;
        tx.commit().await.map_err(database)?;
        Ok(inserted)
    }

    pub async fn usage(&self, query: UsageQuery<'_>) -> Result<Vec<UsageRecord>> {
        let mut condition = Condition::all();
        condition = match query.scope {
            UsageScope::Organization(id) => condition.add(entry::Column::OrganizationId.eq(id)),
            UsageScope::Personal => condition.add(entry::Column::OrganizationId.is_null()),
            UsageScope::All => condition,
        };
        for (column, value) in [
            (entry::Column::GrantId, query.grant_id),
            (entry::Column::UpstreamId, query.upstream_id),
            (entry::Column::UserId, query.user_id),
            (entry::Column::KeyId, query.key_id),
            (entry::Column::Provider, query.provider),
            (entry::Column::CredentialId, query.credential_id),
            (entry::Column::Operation, query.operation),
            (entry::Column::Model, query.model),
        ] {
            if let Some(value) = value {
                condition = condition.add(column.eq(value));
            }
        }
        if let Some(tier) = query.tier {
            use sea_orm::sea_query::{Expr, ExprTrait};
            let field = match self.db.get_database_backend() {
                sea_orm::DbBackend::Postgres => "data::jsonb->'usage'->>'actual_service_tier'",
                _ => "json_extract(data, '$.usage.actual_service_tier')",
            };
            condition = condition.add(Expr::cust(field).eq(tier));
        }
        if let Some(id) = query.downstream_id {
            let linked = link::Entity::find()
                .select_only()
                .column(link::Column::UsageId)
                .filter(link::Column::DownstreamId.eq(id))
                .into_query();
            condition = condition.add(entry::Column::Id.in_subquery(linked));
        }
        let time = entry::Column::EndedAtMs;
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
                        .add(entry::Column::Id.lt(id)),
                ),
            );
        }
        let rows = entry::Entity::find()
            .filter(condition)
            .order_by_desc(time)
            .order_by_desc(entry::Column::Id)
            .limit(query.limit)
            .all(&self.db)
            .await
            .map_err(database)?;

        let mut downstream: HashMap<String, Vec<String>> = HashMap::new();
        for batch in rows.chunks(BATCH as usize) {
            let links = link::Entity::find()
                .filter(link::Column::UsageId.is_in(batch.iter().map(|row| row.id.as_str())))
                .order_by_asc(link::Column::DownstreamId)
                .all(&self.db)
                .await
                .map_err(database)?;
            for link in links {
                downstream
                    .entry(link.usage_id)
                    .or_default()
                    .push(link.downstream_id);
            }
        }
        rows.into_iter()
            .map(|row| {
                let ids = downstream.remove(&row.id).unwrap_or_default();
                from_row(row, ids)
            })
            .collect()
    }

    /// Delete the usage that ended before `before_ms`, in short transactions.
    /// Returns the number of records. Pruning logs never removes usage.
    pub async fn prune_usage(&self, before_ms: i64) -> Result<u64> {
        let mut total = 0;
        loop {
            let deleted = self
                .db
                .execute_raw(Statement::from_sql_and_values(
                    self.db.get_database_backend(),
                    PRUNE,
                    [before_ms.into(), (BATCH as i64).into()],
                ))
                .await
                .map_err(database)?
                .rows_affected();
            total += deleted;
            if deleted < BATCH {
                return Ok(total);
            }
        }
    }
}

pub(crate) mod entry {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_usage")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(indexed)]
        pub upstream_id: String,
        pub user_id: Option<String>,
        pub key_id: Option<String>,
        pub organization_id: Option<String>,
        pub grant_id: Option<String>,
        pub provider: String,
        pub credential_id: String,
        pub operation: String,
        pub model: Option<String>,
        pub started_at_ms: i64,
        pub ended_at_ms: i64,
        pub data: String,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod link {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_usage_links")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub usage_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        #[sea_orm(indexed)]
        pub downstream_id: String,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::entry::Entity",
            from = "Column::UsageId",
            to = "super::entry::Column::Id",
            on_delete = "Cascade"
        )]
        Entry,
    }

    impl ActiveModelBehavior for ActiveModel {}
}
