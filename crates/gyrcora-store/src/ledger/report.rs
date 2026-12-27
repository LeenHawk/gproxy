use super::{
    entity::{State, unit},
    quota::bigint,
    work::Unit,
};
use crate::{Result, Store, database};
use gyrcora_billing::{Access, Identity};
use sea_orm::{
    ColumnTrait, Condition, DbBackend, EntityTrait, ExprTrait, FromQueryResult, QueryFilter,
    QueryOrder, QuerySelect, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, num::NonZeroU32};

/// Whose units a request may see. Everything else is left out.
#[derive(Debug, Clone, Copy)]
pub enum LedgerAccess<'a> {
    Operator,
    /// All members. For those allowed to read the account of an organization.
    Organization(&'a str),
    /// The personal requests of a user.
    User(&'a str),
    Member {
        user: &'a str,
        organization: &'a str,
    },
    Grant(&'a str),
    Key(&'a str),
}

impl<'a> From<&'a Identity> for LedgerAccess<'a> {
    fn from(identity: &'a Identity) -> Self {
        match (&identity.access, &identity.organization_id) {
            (Access::Grant { id, .. }, _) => Self::Grant(id),
            (Access::Key(id), _) => Self::Key(id),
            (Access::Session, Some(organization)) => Self::Member {
                user: &identity.user_id,
                organization,
            },
            (Access::Session, None) => Self::User(&identity.user_id),
        }
    }
}

impl LedgerAccess<'_> {
    fn condition(self) -> Condition {
        use unit::Column::*;
        let owner = match self {
            Self::Operator => return Condition::all(),
            Self::Organization(id) => OrganizationId.eq(id),
            Self::User(id) => UserId.eq(id).and(OrganizationId.is_null()),
            Self::Member { user, organization } => {
                UserId.eq(user).and(OrganizationId.eq(organization))
            }
            Self::Grant(id) => GrantId.eq(id),
            Self::Key(id) => KeyId.eq(id).and(GrantId.is_null()),
        };
        Condition::all().add(owner)
    }
}

/// Filters are combined.
#[derive(Debug, Clone, Copy, Default)]
pub struct LedgerQuery<'a> {
    pub credential_id: Option<&'a str>,
    pub state: Option<State>,
    pub from_ms: Option<i64>,
    pub until_ms: Option<i64>,
}

/// How to split a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Dimension {
    User,
    Organization,
    Key,
    Provider,
    Credential,
    /// The public model.
    Product,
    /// The upstream model.
    Model,
    Operation,
    PriceRule,
    Outcome,
    /// Keyed by the start of the interval. `offset_ms` is the distance to UTC.
    Time {
        width_ms: NonZeroU32,
        offset_ms: i32,
    },
}

/// Counts of requests and what they cost. Each belongs to the time it was sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "BillingStats"))]
pub struct Stats {
    pub key: Option<String>,
    /// Requests of callers, however often they were retried.
    pub units: i64,
    /// Neither settled nor unknown yet.
    pub pending: i64,
    pub succeeded: i64,
    pub partial: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub unknown: i64,
    /// Settled without an amount.
    pub unpriced: i64,
    pub amounts: BTreeMap<String, Amounts>,
}

/// In billionths of the currency unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Amounts {
    pub contract: i64,
    pub estimated: i64,
}

impl Amounts {
    pub fn total(&self) -> i64 {
        self.contract + self.estimated
    }
}

fn matching(access: LedgerAccess<'_>, query: &LedgerQuery<'_>) -> Condition {
    use unit::Column::{CredentialId, OpenedAtMs};
    access
        .condition()
        .add_option(query.credential_id.map(|id| CredentialId.eq(id)))
        .add_option(query.state.map(|state| unit::Column::State.eq(state)))
        .add_option(query.from_ms.map(|from_ms| OpenedAtMs.gte(from_ms)))
        .add_option(query.until_ms.map(|until_ms| OpenedAtMs.lt(until_ms)))
}

fn key(dimension: Option<Dimension>) -> Expr {
    use unit::Column as Unit;
    let column = match dimension {
        None => return Expr::cust("CAST(NULL AS TEXT)"),
        Some(Dimension::User) => Unit::UserId,
        Some(Dimension::Organization) => Unit::OrganizationId,
        Some(Dimension::Key) => Unit::KeyId,
        Some(Dimension::Provider) => Unit::Provider,
        Some(Dimension::Credential) => Unit::CredentialId,
        Some(Dimension::Product) => Unit::Product,
        Some(Dimension::Model) => Unit::Model,
        Some(Dimension::Operation) => Unit::Operation,
        Some(Dimension::PriceRule) => Unit::PriceRule,
        Some(Dimension::Outcome) => Unit::Outcome,
        // Without parameters, so that both databases see the same expression
        // in SELECT and GROUP BY.
        Some(Dimension::Time {
            width_ms,
            offset_ms,
        }) => {
            return Expr::cust(format!(
                "CAST((opened_at_ms + ({offset_ms})) / {width_ms} * {width_ms} - ({offset_ms}) \
                 AS TEXT)"
            ));
        }
    };
    Expr::col(column)
}

#[derive(FromQueryResult)]
struct Counts {
    key: Option<String>,
    units: i64,
    pending: i64,
    succeeded: i64,
    partial: i64,
    failed: i64,
    cancelled: i64,
    unknown: i64,
    unpriced: i64,
}

#[derive(FromQueryResult)]
struct Sums {
    key: Option<String>,
    currency: String,
    contract: i64,
    estimated: i64,
}

impl Store {
    /// Summarize units by one dimension, or in one row.
    pub async fn ledger_stats(
        &self,
        access: LedgerAccess<'_>,
        query: &LedgerQuery<'_>,
        by: Option<Dimension>,
    ) -> Result<Vec<Stats>> {
        let mut base = unit::Entity::find()
            .select_only()
            .expr_as(key(by), "key")
            .filter(matching(access, query));
        if by.is_some() {
            base = base.group_by(key(by));
        }
        let mut counts = base.clone().expr_as(
            Expr::cust(
                "COUNT(DISTINCT CASE WHEN state <> 'released' THEN COALESCE(call_id, id) END)",
            ),
            "units",
        );
        for (name, counted) in [
            ("pending", "state IN ('open', 'sent')"),
            ("succeeded", "outcome = 'succeeded'"),
            ("partial", "outcome = 'partial'"),
            ("failed", "outcome = 'failed'"),
            ("cancelled", "outcome = 'cancelled'"),
            ("unknown", "state = 'unknown'"),
            ("unpriced", "state = 'settled' AND basis IS NULL"),
        ] {
            let count = format!("COUNT(CASE WHEN {counted} THEN 1 END)");
            counts = counts.expr_as(Expr::cust(count), name);
        }
        let mut sums = base
            .column(unit::Column::Currency)
            .filter(unit::Column::Currency.is_not_null())
            .group_by(unit::Column::Currency);
        for basis in ["contract", "estimated"] {
            let sum = format!("SUM(CASE basis WHEN '{basis}' THEN nanos ELSE 0 END)");
            sums = sums.expr_as(bigint(Expr::cust(sum)), basis);
        }
        let counts = counts.into_model::<Counts>().all(&self.db).await;
        let sums = sums.into_model::<Sums>().all(&self.db).await;
        let mut stats: BTreeMap<Option<String>, Stats> = BTreeMap::new();
        for row in counts.map_err(database)? {
            let entry = Stats {
                key: row.key.clone(),
                units: row.units,
                pending: row.pending,
                succeeded: row.succeeded,
                partial: row.partial,
                failed: row.failed,
                cancelled: row.cancelled,
                unknown: row.unknown,
                unpriced: row.unpriced,
                amounts: BTreeMap::new(),
            };
            stats.insert(row.key, entry);
        }
        for row in sums.map_err(database)? {
            if let Some(entry) = stats.get_mut(&row.key) {
                let amounts = Amounts {
                    contract: row.contract,
                    estimated: row.estimated,
                };
                entry.amounts.insert(row.currency, amounts);
            }
        }
        Ok(stats.into_values().collect())
    }

    /// All input and output tokens.
    pub async fn ledger_tokens(&self, access: LedgerAccess<'_>) -> Result<(i64, i64)> {
        let sum = |metric: &str| {
            let value = match self.db.get_database_backend() {
                DbBackend::Postgres => format!("CAST(quantities AS json) ->> '{metric}'"),
                _ => format!("json_extract(quantities, '$.{metric}')"),
            };
            Expr::cust(format!(
                "CAST(COALESCE(SUM(CAST({value} AS BIGINT)), 0) AS BIGINT)"
            ))
        };
        let totals = unit::Entity::find()
            .select_only()
            .expr_as(sum("input_tokens"), "input")
            .expr_as(sum("output_tokens"), "output")
            .filter(access.condition())
            .into_tuple()
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(totals.unwrap_or_default())
    }

    /// List units, the latest first. `before` is the time and ID of the last
    /// one of the previous page.
    pub async fn ledger_units(
        &self,
        access: LedgerAccess<'_>,
        query: &LedgerQuery<'_>,
        before: Option<(i64, &str)>,
        limit: u64,
    ) -> Result<Vec<Unit>> {
        use unit::Column::{Id, OpenedAtMs};
        let page =
            before.map(|(at_ms, id)| OpenedAtMs.lt(at_ms).or(OpenedAtMs.eq(at_ms).and(Id.lt(id))));
        unit::Entity::find()
            .filter(matching(access, query).add_option(page))
            .order_by_desc(OpenedAtMs)
            .order_by_desc(Id)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(Unit::from_row)
            .collect()
    }
}
