use super::{
    entity::{
        Basis, Effect, Outcome, Side, State, entry, group_set, movement, quantity, unit, window,
    },
    quota::{Measure, bigint},
    work::{Unit, metric},
};
use crate::{Result, Store, UsageScope, database};
use gpmux_billing::{Access, Identity};
use gpmux_metering::Metric;
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, ExprTrait, FromQueryResult, JoinType, QueryFilter,
    QueryOrder, QuerySelect, QueryTrait, Select,
    sea_query::{Expr, IntoColumnRef},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, num::NonZeroU32};

/// Whose units a request may see. Everything else is left out, and all but the
/// operator see only sales.
#[derive(Debug, Clone, Copy)]
pub enum LedgerAccess<'a> {
    Operator,
    /// All members. For those allowed to read the account of an organization.
    Organization(&'a str),
    /// The personal calls of a user.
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
        Condition::all().add(owner).add(Side.eq(super::Side::Sale))
    }
}

type Any<'a> = Option<&'a [&'a str]>;

/// Filters are combined. Within a list any value matches, and an empty list
/// matches nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct LedgerQuery<'a> {
    pub side: Side,
    pub scope: UsageScope<'a>,
    pub call_id: Option<&'a str>,
    pub users: Any<'a>,
    pub keys: Any<'a>,
    pub grants: Any<'a>,
    pub clients: Any<'a>,
    /// Quoted for sales, actual for costs.
    pub providers: Any<'a>,
    pub credentials: Any<'a>,
    pub accounts: Any<'a>,
    /// Products for sales, upstream models for costs.
    pub models: Any<'a>,
    pub operations: Any<'a>,
    pub purposes: Any<'a>,
    pub price_rules: Any<'a>,
    /// Membership when the unit was opened. For today's members use `users`.
    pub user_groups: Any<'a>,
    pub provider_groups: Any<'a>,
    pub model_groups: Any<'a>,
    pub state: Option<State>,
    pub outcome: Option<Outcome>,
    pub from_ms: Option<i64>,
    pub until_ms: Option<i64>,
}

/// How to split a report. With groups, a unit appears once in each of its
/// groups, so those rows must not be added up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Dimension {
    User,
    Organization,
    Key,
    Grant,
    Client,
    Provider,
    Credential,
    Account,
    Model,
    Operation,
    Purpose,
    PriceRule,
    Outcome,
    UserGroup,
    ProviderGroup,
    ModelGroup,
    /// Keyed by the start of the interval. `offset_ms` is the distance to UTC.
    Time {
        width_ms: NonZeroU32,
        offset_ms: i32,
    },
}

/// Counts of units, and their totals. The time of a unit is when it was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "BillingStats"))]
pub struct Stats {
    pub key: Option<String>,
    /// Without those rejected or released.
    pub units: i64,
    /// Neither settled nor unknown yet.
    pub pending: i64,
    pub succeeded: i64,
    pub partial: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub rejected: i64,
    pub unknown: i64,
    /// Settled without an amount.
    pub unpriced: i64,
    /// Settled without any quantity.
    pub unmeasured: i64,
    pub amounts: BTreeMap<String, Amounts>,
    /// Details overlap their parent, see [`Metric`].
    pub quantities: BTreeMap<Metric, i64>,
}

/// In billionths of the currency unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Amounts {
    pub confirmed: i64,
    pub contract: i64,
    pub estimated: i64,
    pub adjusted: i64,
}

impl Amounts {
    pub fn total(&self) -> i64 {
        self.confirmed + self.contract + self.estimated + self.adjusted
    }
}

/// What was posted, by the time of posting. Corrections of older units appear
/// here as differences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromQueryResult)]
pub struct Posting {
    pub key: Option<String>,
    pub currency: String,
    pub settled: i64,
    pub adjusted: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub revision: i64,
    pub effect: Effect,
    pub currency: Option<String>,
    pub nanos: i64,
    pub basis: Option<Basis>,
    pub posted_at_ms: i64,
    /// The [`Settlement`](super::Settlement) or
    /// [`Adjustment`](super::Adjustment) as it was posted.
    pub evidence: Value,
}

/// What a revision did to a window. Revision 0 is the admission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Movement {
    pub revision: i64,
    pub window_id: i64,
    pub rule_id: String,
    pub subject: String,
    pub measure: Measure,
    pub used: i64,
    pub held: i64,
    pub used_after: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UnitDetail {
    pub unit: Unit,
    pub quantities: BTreeMap<Metric, i64>,
    pub entries: Vec<Entry>,
    /// Only for the operator and the organization, because the totals of a
    /// shared window reveal what others use.
    pub movements: Vec<Movement>,
}

fn matching(access: LedgerAccess<'_>, query: &LedgerQuery<'_>) -> Condition {
    use unit::Column as Unit;
    let mut condition = access.condition().add(Unit::Side.eq(query.side));
    condition = match query.scope {
        UsageScope::All => condition,
        UsageScope::Personal => condition.add(Unit::OrganizationId.is_null()),
        UsageScope::Organization(id) => condition.add(Unit::OrganizationId.eq(id)),
    };
    for (column, values) in [
        (Unit::UserId, query.users),
        (Unit::KeyId, query.keys),
        (Unit::GrantId, query.grants),
        (Unit::ClientId, query.clients),
        (Unit::Provider, query.providers),
        (Unit::CredentialId, query.credentials),
        (Unit::AccountId, query.accounts),
        (Unit::Model, query.models),
        (Unit::Operation, query.operations),
        (Unit::Purpose, query.purposes),
        (Unit::PriceRule, query.price_rules),
    ] {
        if let Some(values) = values {
            condition = condition.add(column.is_in(values.iter().copied()));
        }
    }
    for (column, groups) in [
        (Unit::UserGroups, query.user_groups),
        (Unit::ProviderGroups, query.provider_groups),
        (Unit::ModelGroups, query.model_groups),
    ] {
        if let Some(groups) = groups {
            let sets = group_set::Entity::find()
                .select_only()
                .column(group_set::Column::SetId)
                .filter(group_set::Column::GroupId.is_in(groups.iter().copied()))
                .into_query();
            condition = condition.add(column.in_subquery(sets));
        }
    }
    condition
        .add_option(query.call_id.map(|id| Unit::CallId.eq(id)))
        .add_option(query.state.map(|state| Unit::State.eq(state)))
        .add_option(query.outcome.map(|outcome| Unit::Outcome.eq(outcome)))
}

fn period(time: impl ColumnTrait, query: &LedgerQuery<'_>) -> Condition {
    Condition::all()
        .add_option(query.from_ms.map(|from_ms| time.gte(from_ms)))
        .add_option(query.until_ms.map(|until_ms| time.lt(until_ms)))
}

/// Add the key of each row and group by it. `time` is a qualified column.
fn split(
    mut select: Select<unit::Entity>,
    dimension: Option<Dimension>,
    time: &'static str,
) -> Select<unit::Entity> {
    use unit::Column as Unit;
    let mut by_group = |column: Unit| {
        QuerySelect::query(&mut select).join(
            JoinType::LeftJoin,
            group_set::Entity,
            Expr::col((unit::Entity, column)).equals((group_set::Entity, group_set::Column::SetId)),
        );
        Expr::col((group_set::Entity, group_set::Column::GroupId))
    };
    let column = |column: Unit| Expr::col((unit::Entity, column).into_column_ref());
    let key = match dimension {
        None => return select.expr_as(Expr::cust("CAST(NULL AS TEXT)"), "key"),
        Some(Dimension::User) => column(Unit::UserId),
        Some(Dimension::Organization) => column(Unit::OrganizationId),
        Some(Dimension::Key) => column(Unit::KeyId),
        Some(Dimension::Grant) => column(Unit::GrantId),
        Some(Dimension::Client) => column(Unit::ClientId),
        Some(Dimension::Provider) => column(Unit::Provider),
        Some(Dimension::Credential) => column(Unit::CredentialId),
        Some(Dimension::Account) => column(Unit::AccountId),
        Some(Dimension::Model) => column(Unit::Model),
        Some(Dimension::Operation) => column(Unit::Operation),
        Some(Dimension::Purpose) => column(Unit::Purpose),
        Some(Dimension::PriceRule) => column(Unit::PriceRule),
        Some(Dimension::Outcome) => column(Unit::Outcome),
        Some(Dimension::UserGroup) => by_group(Unit::UserGroups),
        Some(Dimension::ProviderGroup) => by_group(Unit::ProviderGroups),
        Some(Dimension::ModelGroup) => by_group(Unit::ModelGroups),
        // Without parameters, so that both databases see the same expression
        // in SELECT and GROUP BY.
        Some(Dimension::Time {
            width_ms,
            offset_ms,
        }) => Expr::cust(format!(
            "CAST(({time} + ({offset_ms})) / {width_ms} * {width_ms} - ({offset_ms}) AS TEXT)"
        )),
    };
    let mut select = select.expr_as(key.clone(), "key");
    QuerySelect::query(&mut select).add_group_by([key]);
    select
}

#[derive(FromQueryResult)]
struct Totals {
    key: Option<String>,
    currency: Option<String>,
    units: i64,
    pending: i64,
    succeeded: i64,
    partial: i64,
    failed: i64,
    cancelled: i64,
    rejected: i64,
    unknown: i64,
    unpriced: i64,
    unmeasured: i64,
    confirmed: i64,
    contract: i64,
    estimated: i64,
    adjusted: i64,
}

impl Store {
    /// Summarize units by one dimension, or in one row. Without units the
    /// result is empty. To compare sales with costs, run both with the same
    /// filters and subtract only within a currency.
    pub async fn ledger_stats(
        &self,
        access: LedgerAccess<'_>,
        query: &LedgerQuery<'_>,
        by: Option<Dimension>,
    ) -> Result<Vec<Stats>> {
        const TIME: &str = "gpmux_ledger_units.opened_at_ms";
        let condition = matching(access, query).add(period(unit::Column::OpenedAtMs, query));

        let mut select = split(unit::Entity::find().select_only(), by, TIME)
            .column(unit::Column::Currency)
            .group_by(unit::Column::Currency)
            .filter(condition.clone());
        for (name, counted) in [
            ("units", "state NOT IN ('rejected', 'released')"),
            ("pending", "state IN ('open', 'sent')"),
            ("succeeded", "outcome = 'succeeded'"),
            ("partial", "outcome = 'partial'"),
            ("failed", "outcome = 'failed'"),
            ("cancelled", "outcome = 'cancelled'"),
            ("rejected", "state = 'rejected'"),
            ("unknown", "state = 'unknown'"),
            ("unpriced", "state = 'settled' AND basis IS NULL"),
            ("unmeasured", "state = 'settled' AND NOT measured"),
        ] {
            let count = format!("COUNT(CASE WHEN {counted} THEN 1 END)");
            select = select.expr_as(Expr::cust(count), name);
        }
        for (name, amount) in [
            (
                "confirmed",
                "CASE basis WHEN 'confirmed' THEN settled_nanos ELSE 0 END",
            ),
            (
                "contract",
                "CASE basis WHEN 'contract' THEN settled_nanos ELSE 0 END",
            ),
            (
                "estimated",
                "CASE basis WHEN 'estimated' THEN settled_nanos ELSE 0 END",
            ),
            ("adjusted", "adjusted_nanos"),
        ] {
            select = select.expr_as(bigint(Expr::cust(format!("SUM({amount})"))), name);
        }
        let totals = select
            .into_model::<Totals>()
            .all(&self.db)
            .await
            .map_err(database)?;

        let mut select = split(unit::Entity::find().select_only(), by, TIME)
            .column(quantity::Column::Metric)
            .expr_as(bigint(quantity::Column::Quantity.sum()), "quantity")
            .group_by(quantity::Column::Metric)
            .filter(condition);
        QuerySelect::query(&mut select).join(
            JoinType::InnerJoin,
            quantity::Entity,
            Condition::all()
                .add(same(
                    unit::Column::Side,
                    quantity::Entity,
                    quantity::Column::Side,
                ))
                .add(same(
                    unit::Column::Id,
                    quantity::Entity,
                    quantity::Column::UnitId,
                )),
        );
        let quantities: Vec<(Option<String>, String, i64)> =
            select.into_tuple().all(&self.db).await.map_err(database)?;

        let mut stats: BTreeMap<Option<String>, Stats> = BTreeMap::new();
        for row in totals {
            let entry = stats.entry(row.key.clone()).or_insert_with(|| Stats {
                key: row.key,
                ..Stats::default()
            });
            entry.units += row.units;
            entry.pending += row.pending;
            entry.succeeded += row.succeeded;
            entry.partial += row.partial;
            entry.failed += row.failed;
            entry.cancelled += row.cancelled;
            entry.rejected += row.rejected;
            entry.unknown += row.unknown;
            entry.unpriced += row.unpriced;
            entry.unmeasured += row.unmeasured;
            if let Some(currency) = row.currency {
                entry.amounts.insert(
                    currency,
                    Amounts {
                        confirmed: row.confirmed,
                        contract: row.contract,
                        estimated: row.estimated,
                        adjusted: row.adjusted,
                    },
                );
            }
        }
        for (key, name, quantity) in quantities {
            if let Some(entry) = stats.get_mut(&key) {
                entry.quantities.insert(metric(name)?, quantity);
            }
        }
        Ok(stats.into_values().collect())
    }

    /// Sum the entries posted in the period of the query.
    pub async fn ledger_postings(
        &self,
        access: LedgerAccess<'_>,
        query: &LedgerQuery<'_>,
        by: Option<Dimension>,
    ) -> Result<Vec<Posting>> {
        let select = unit::Entity::find().select_only();
        let mut select = split(select, by, "gpmux_ledger_entries.posted_at_ms")
            .column(entry::Column::Currency)
            .group_by(entry::Column::Currency)
            .filter(matching(access, query))
            .filter(period(entry::Column::PostedAtMs, query))
            .filter(entry::Column::Currency.is_not_null());
        for (name, effect) in [("settled", "<>"), ("adjusted", "=")] {
            let sum = format!("SUM(CASE WHEN effect {effect} 'adjusted' THEN nanos ELSE 0 END)");
            select = select.expr_as(bigint(Expr::cust(sum)), name);
        }
        QuerySelect::query(&mut select).join(
            JoinType::InnerJoin,
            entry::Entity,
            Condition::all()
                .add(same(unit::Column::Side, entry::Entity, entry::Column::Side))
                .add(same(unit::Column::Id, entry::Entity, entry::Column::UnitId)),
        );
        select.into_model().all(&self.db).await.map_err(database)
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
            .filter(period(OpenedAtMs, query))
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

    /// Everything behind the amount of one unit. The attempts of a call are
    /// listed by [`Store::ledger_units`] with its `call_id`.
    pub async fn ledger_unit(
        &self,
        access: LedgerAccess<'_>,
        side: Side,
        id: &str,
    ) -> Result<Option<UnitDetail>> {
        let row = unit::Entity::find_by_id((side, id.to_owned()))
            .filter(access.condition())
            .one(&self.db)
            .await
            .map_err(database)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let quantities = quantity::Entity::find()
            .filter(quantity::Column::Side.eq(side))
            .filter(quantity::Column::UnitId.eq(id))
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(|row| Ok((metric(row.metric)?, row.quantity)))
            .collect::<Result<_>>()?;
        let entries = entry::Entity::find()
            .filter(entry::Column::Side.eq(side))
            .filter(entry::Column::UnitId.eq(id))
            .order_by_asc(entry::Column::Revision)
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(|row| {
                Ok(Entry {
                    revision: row.revision,
                    effect: row.effect,
                    currency: row.currency,
                    nanos: row.nanos,
                    basis: row.basis,
                    posted_at_ms: row.posted_at_ms,
                    evidence: serde_json::from_str(&row.data)?,
                })
            })
            .collect::<Result<_>>()?;
        let movements = match access {
            LedgerAccess::Operator | LedgerAccess::Organization(_) => {
                self.movements(side, id).await?
            }
            _ => Vec::new(),
        };
        Ok(Some(UnitDetail {
            unit: Unit::from_row(row)?,
            quantities,
            entries,
            movements,
        }))
    }

    async fn movements(&self, side: Side, id: &str) -> Result<Vec<Movement>> {
        let rows = movement::Entity::find()
            .filter(movement::Column::Side.eq(side))
            .filter(movement::Column::UnitId.eq(id))
            .order_by_asc(movement::Column::Revision)
            .order_by_asc(movement::Column::WindowId)
            .all(&self.db)
            .await
            .map_err(database)?;
        let windows: BTreeMap<i64, window::Model> = window::Entity::find()
            .filter(window::Column::Id.is_in(rows.iter().map(|row| row.window_id)))
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(|row| (row.id, row))
            .collect();
        rows.into_iter()
            .filter_map(|row| Some((windows.get(&row.window_id)?, row)))
            .map(|(window, row)| {
                Ok(Movement {
                    revision: row.revision,
                    window_id: row.window_id,
                    rule_id: window.rule_id.clone(),
                    subject: window.subject.clone(),
                    measure: serde_json::from_str(&window.measure)?,
                    used: row.used,
                    held: row.held,
                    used_after: row.used_after,
                })
            })
            .collect()
    }
}

fn same<E: EntityTrait>(unit: unit::Column, entity: E, column: E::Column) -> Expr {
    Expr::col((unit::Entity, unit)).equals((entity, column))
}
