use super::entity::{movement, unit, window};
use crate::{Error, Result, Store, database};
use gpmux_metering::Metric;
use sea_orm::{
    ActiveValue::{NotSet, Set},
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, EntityTrait, ExprTrait,
    IntoActiveModel, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Expr, OnConflict},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a window counts. A settlement moves a window by the change of this
/// measure, so budgets over combined or converted amounts use a custom metric.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Measure {
    /// Billionths of one unit of this currency.
    Money(String),
    Quantity(Metric),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerPeriod"))]
pub enum Period {
    /// A calendar or anchored period identified by its number, 0 for a total.
    /// The end is required for all but totals.
    Cycle { cycle: i64, ends_at_ms: Option<i64> },
    /// Starts with the first unit that is admitted.
    FirstUse { length_ms: i64 },
    /// The time up to now, by the time units were opened.
    Rolling { length_ms: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Enforcement {
    /// Only count.
    Notify,
    /// Refuse once the maximum is reached, or would be by `amount`, which is the
    /// part known in advance. Concurrent work can overshoot.
    Soft,
    /// Reserve `amount`, the upper bound of the work.
    Strict,
}

/// One matched rule, applied to one unit of work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerLimit"))]
pub struct Limit {
    pub rule_id: String,
    /// Units with an equal subject share the window. Use an encoding without
    /// collisions, such as the JSON of `gpmux_billing::quota::Subject`.
    pub subject: String,
    pub measure: Measure,
    pub period: Period,
    pub maximum: i64,
    pub enforcement: Enforcement,
    pub amount: i64,
}

/// The state of the window a limit applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Balance<'a> {
    pub limit: &'a Limit,
    /// None if nothing has used the window yet.
    pub window_id: Option<i64>,
    pub used: i64,
    pub held: i64,
    pub pending: i64,
    pub resets_at_ms: Option<i64>,
}

impl Balance<'_> {
    pub fn remaining(&self) -> i64 {
        self.limit
            .maximum
            .saturating_sub(self.used)
            .saturating_sub(self.held)
    }

    /// Whether the limit admits its `amount` now.
    pub fn allows(&self) -> bool {
        if self.pending > 0 && self.limit.enforcement != Enforcement::Notify {
            return false;
        }
        match self.limit.enforcement {
            Enforcement::Notify => true,
            Enforcement::Soft => self.remaining() > 0 && self.limit.amount <= self.remaining(),
            Enforcement::Strict => self.limit.amount <= self.remaining(),
        }
    }
}

/// A committed change of one window. Changes of a window are serialized, so a
/// threshold between `used_before` and `used` was crossed by this change alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub window_id: i64,
    pub rule_id: String,
    pub subject: String,
    pub used_before: i64,
    pub used: i64,
    pub held: i64,
    pub resets_at_ms: Option<i64>,
}

/// What [`Store::reconcile_quota`] added to the stored totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Drift {
    pub used: i64,
    pub held: i64,
}

impl Limit {
    fn covers(&self, measure: &str, row: &window::Model) -> bool {
        row.rule_id == self.rule_id
            && row.subject == self.subject
            && row.measure == measure
            && match self.period {
                Period::Cycle { cycle, .. } => row.cycle == Some(cycle),
                Period::FirstUse { length_ms } => {
                    !is_rolling(row) && row.length_ms == Some(length_ms)
                }
                Period::Rolling { length_ms } => {
                    is_rolling(row) && row.length_ms == Some(length_ms)
                }
            }
    }

    fn balance(&self, row: Option<&window::Model>) -> Balance<'_> {
        Balance {
            limit: self,
            window_id: row.map(|row| row.id),
            used: row.map_or(0, |row| row.used),
            held: row.map_or(0, |row| row.held),
            pending: row.map_or(0, |row| row.pending),
            resets_at_ms: match (row, self.period) {
                (Some(row), _) => row.ends_at_ms,
                (None, Period::Cycle { ends_at_ms, .. }) => ends_at_ms,
                _ => None,
            },
        }
    }

    fn open(&self, measure: String, generation: i64, at_ms: i64) -> window::ActiveModel {
        let (cycle, length_ms, ends_at_ms) = match self.period {
            Period::Cycle { cycle, ends_at_ms } => (Some(cycle), None, ends_at_ms),
            Period::FirstUse { length_ms } => (None, Some(length_ms), Some(at_ms + length_ms)),
            Period::Rolling { length_ms } => (None, Some(length_ms), None),
        };
        window::ActiveModel {
            id: NotSet,
            rule_id: Set(self.rule_id.clone()),
            subject: Set(self.subject.clone()),
            generation: Set(generation),
            measure: Set(measure),
            cycle: Set(cycle),
            length_ms: Set(length_ms),
            starts_at_ms: Set(at_ms),
            ends_at_ms: Set(ends_at_ms),
            closed: Set(false),
            used: Set(0),
            held: Set(0),
            pending: Set(0),
        }
    }
}

fn is_rolling(row: &window::Model) -> bool {
    row.length_ms.is_some() && row.ends_at_ms.is_none()
}

fn measures<'a>(limits: impl IntoIterator<Item = &'a Limit>) -> Result<Vec<String>> {
    limits
        .into_iter()
        .map(|limit| Ok(serde_json::to_string(&limit.measure)?))
        .collect()
}

fn same_owner(limits: &[&Limit]) -> Condition {
    use window::Column::{RuleId, Subject};
    Condition::all()
        .add(RuleId.is_in(limits.iter().map(|limit| limit.rule_id.as_str())))
        .add(Subject.is_in(limits.iter().map(|limit| limit.subject.as_str())))
}

/// The running windows of these rules and subjects, always locked in the same
/// order. A few rows may belong to other combinations of the two.
async fn running(
    db: &impl ConnectionTrait,
    limits: &[&Limit],
    at_ms: i64,
    lock: bool,
) -> Result<Vec<window::Model>> {
    use window::Column::*;
    let mut select = window::Entity::find()
        .filter(same_owner(limits))
        .filter(Closed.eq(false))
        .filter(EndsAtMs.is_null().or(EndsAtMs.gt(at_ms)))
        .order_by_asc(RuleId)
        .order_by_asc(Subject)
        .order_by_asc(Generation);
    if lock {
        select = select.lock_exclusive();
    }
    let mut rows = select.all(db).await.map_err(database)?;
    roll(db, &mut rows, at_ms).await?;
    Ok(rows)
}

/// Replace the snapshot of rolling windows by what is still inside them.
async fn roll(db: &impl ConnectionTrait, rows: &mut [window::Model], at_ms: i64) -> Result<()> {
    use movement::Column::{AtMs, Used, WindowId};
    let mut inside = Condition::any();
    for row in rows.iter() {
        if let (true, Some(length_ms)) = (is_rolling(row), row.length_ms) {
            inside = inside.add(WindowId.eq(row.id).and(AtMs.gt(at_ms - length_ms)));
        }
    }
    if inside.is_empty() {
        return Ok(());
    }
    let sums: BTreeMap<i64, i64> = movement::Entity::find()
        .select_only()
        .column(WindowId)
        .expr(bigint(Used.sum()))
        .filter(inside)
        .group_by(WindowId)
        .into_tuple::<(i64, i64)>()
        .all(db)
        .await
        .map_err(database)?
        .into_iter()
        .collect();
    for row in rows.iter_mut().filter(|row| is_rolling(row)) {
        row.used = sums.get(&row.id).copied().unwrap_or(0);
    }
    Ok(())
}

/// PostgreSQL adds BIGINT values up to a NUMERIC.
pub(super) fn bigint(expr: impl Into<Expr>) -> Expr {
    expr.into().cast_as("BIGINT")
}

async fn save(tx: &DatabaseTransaction, rows: Vec<window::Model>) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    window::Entity::insert_many(rows.into_iter().map(IntoActiveModel::into_active_model))
        .on_conflict(
            OnConflict::column(window::Column::Id)
                .update_columns([
                    window::Column::Used,
                    window::Column::Held,
                    window::Column::Pending,
                ])
                .to_owned(),
        )
        .exec_without_returning(tx)
        .await
        .map_err(database)?;
    Ok(())
}

async fn record(tx: &DatabaseTransaction, rows: Vec<movement::Model>) -> Result<()> {
    movement::Entity::insert_many(rows.into_iter().map(IntoActiveModel::into_active_model))
        .exec_without_returning(tx)
        .await
        .map_err(database)?;
    Ok(())
}

/// Bind new units to their windows and reserve what is strict, all or nothing.
/// Returns the limits that refused.
pub(super) async fn reserve<'a>(
    tx: &DatabaseTransaction,
    requests: &[(&unit::Model, &'a Limit)],
) -> Result<Vec<Balance<'a>>> {
    let Some(at_ms) = requests.iter().map(|(unit, _)| unit.opened_at_ms).min() else {
        return Ok(Vec::new());
    };
    let limits: Vec<_> = requests.iter().map(|(_, limit)| *limit).collect();
    let measures = measures(limits.iter().copied())?;
    let strict = limits
        .iter()
        .any(|limit| limit.enforcement == Enforcement::Strict);
    let find = |rows: &[window::Model], index: usize| {
        rows.iter()
            .position(|row| limits[index].covers(&measures[index], row))
    };
    let missing = |rows: &[window::Model]| {
        (0..limits.len())
            .filter(|index| find(rows, *index).is_none())
            .collect::<Vec<_>>()
    };

    // Create before locking. A window found only after locking others would be
    // locked out of order.
    let mut rows = running(tx, &limits, at_ms, false).await?;
    let mut attempts = 0;
    while !missing(&rows).is_empty() {
        // Another instance can take the generation for a different window.
        if attempts == 8 {
            return Err(Error::Conflict);
        }
        attempts += 1;
        let latest: BTreeMap<(String, String), i64> = window::Entity::find()
            .select_only()
            .columns([window::Column::RuleId, window::Column::Subject])
            .expr(window::Column::Generation.max())
            .filter(same_owner(&limits))
            .group_by(window::Column::RuleId)
            .group_by(window::Column::Subject)
            .into_tuple::<(String, String, i64)>()
            .all(tx)
            .await
            .map_err(database)?
            .into_iter()
            .map(|(rule, subject, generation)| ((rule, subject), generation))
            .collect();
        // A concurrent first use might have committed between reading
        // active windows and MAX(generation). Never open a second copy.
        if !latest.is_empty() {
            rows = running(tx, &limits, at_ms, false).await?;
        }
        let mut created = BTreeMap::new();
        for index in missing(&rows) {
            let owner = (limits[index].rule_id.clone(), limits[index].subject.clone());
            let generation = latest.get(&owner).map_or(1, |latest| latest + 1);
            let row = limits[index].open(
                measures[index].clone(),
                generation,
                requests[index].0.opened_at_ms,
            );
            created.insert(owner, row);
        }
        if created.is_empty() {
            break;
        }
        window::Entity::insert_many(created.into_values())
            .on_conflict(
                OnConflict::columns([
                    window::Column::RuleId,
                    window::Column::Subject,
                    window::Column::Generation,
                ])
                .do_nothing()
                .to_owned(),
            )
            .exec_without_returning(tx)
            .await
            .map_err(database)?;
        rows = running(tx, &limits, at_ms, false).await?;
    }
    if strict {
        rows = running(tx, &limits, at_ms, true).await?;
        // Reset in between.
        if !missing(&rows).is_empty() {
            return Err(Error::Conflict);
        }
    }

    let mut refused = Vec::new();
    let mut movements = Vec::with_capacity(limits.len());
    for (index, (unit, limit)) in requests.iter().enumerate() {
        let Some(row) = find(&rows, index).map(|found| &mut rows[found]) else {
            continue;
        };
        let balance = limit.balance(Some(row));
        if !balance.allows() {
            refused.push(balance);
        }
        let held = match limit.enforcement {
            Enforcement::Strict => limit.amount,
            _ => 0,
        };
        row.held = row.held.saturating_add(held);
        movements.push(movement::Model {
            side: unit.side,
            unit_id: unit.id.clone(),
            window_id: row.id,
            revision: 0,
            pending: 0,
            used: 0,
            held,
            used_after: row.used,
            at_ms: unit.opened_at_ms,
        });
    }
    if refused.is_empty() {
        record(tx, movements).await?;
        if strict {
            save(tx, rows).await?;
        }
    }
    Ok(refused)
}

/// What one unit has in one window.
pub(super) struct Share {
    pub measure: Measure,
    /// The original reservation.
    pub bound: i64,
    pub held: i64,
}

/// Move all windows of a locked unit. `change` returns the used amount to add
/// and the reservation to keep. Also returns whether any reservation is left.
pub(super) async fn post(
    tx: &DatabaseTransaction,
    unit: &unit::Model,
    now_ms: i64,
    pending: Option<bool>,
    change: impl Fn(&Share) -> (i64, i64),
) -> Result<(Vec<Change>, bool)> {
    use movement::Column::{Held, Pending, Side, UnitId, WindowId};
    let shares: BTreeMap<i64, (i64, i64, i64)> = movement::Entity::find()
        .select_only()
        .column(WindowId)
        .expr(Held.max())
        .expr(bigint(Held.sum()))
        .expr(bigint(Pending.sum()))
        .filter(Side.eq(unit.side))
        .filter(UnitId.eq(unit.id.as_str()))
        .group_by(WindowId)
        .into_tuple::<(i64, i64, i64, i64)>()
        .all(tx)
        .await
        .map_err(database)?
        .into_iter()
        .map(|(id, bound, held, pending)| (id, (bound, held, pending)))
        .collect();
    if shares.is_empty() {
        return Ok((Vec::new(), false));
    }
    let mut rows = window::Entity::find()
        .filter(window::Column::Id.is_in(shares.keys().copied()))
        .order_by_asc(window::Column::RuleId)
        .order_by_asc(window::Column::Subject)
        .order_by_asc(window::Column::Generation)
        .lock_exclusive()
        .all(tx)
        .await
        .map_err(database)?;
    roll(tx, &mut rows, now_ms).await?;

    let mut reserved = false;
    let mut changes = Vec::new();
    let mut movements = Vec::new();
    let mut moved = Vec::new();
    for mut row in rows {
        let (bound, held, was_pending) = shares[&row.id];
        let share = Share {
            measure: serde_json::from_str(&row.measure)?,
            bound,
            held,
        };
        let (used, keep) = change(&share);
        reserved |= keep > 0;
        let pending = match (&share.measure, pending) {
            (Measure::Money(_), Some(unknown)) => i64::from(unknown) - was_pending,
            _ => 0,
        };
        if used == 0 && keep == held && pending == 0 {
            continue;
        }
        let used_before = row.used;
        row.pending += pending;
        row.used = row.used.checked_add(used).ok_or(Error::Conflict)?;
        row.held = row.held.checked_add(keep - held).ok_or(Error::Conflict)?;
        movements.push(movement::Model {
            side: unit.side,
            unit_id: unit.id.clone(),
            window_id: row.id,
            revision: unit.revision,
            used,
            held: keep - held,
            pending,
            used_after: row.used,
            at_ms: unit.opened_at_ms,
        });
        changes.push(Change {
            window_id: row.id,
            rule_id: row.rule_id.clone(),
            subject: row.subject.clone(),
            used_before,
            used: row.used,
            held: row.held,
            resets_at_ms: row.ends_at_ms,
        });
        moved.push(row);
    }
    if !moved.is_empty() {
        record(tx, movements).await?;
        save(tx, moved).await?;
    }
    Ok((changes, reserved))
}

impl Store {
    /// Read the windows of any number of limits at once, in the order given.
    /// Nothing is reserved or created.
    pub async fn quotas<'a>(&self, limits: &'a [Limit], at_ms: i64) -> Result<Vec<Balance<'a>>> {
        if limits.is_empty() {
            return Ok(Vec::new());
        }
        let owners: Vec<_> = limits.iter().collect();
        let rows = running(&self.db, &owners, at_ms, false).await?;
        let mut index: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for row in &rows {
            index
                .entry((row.rule_id.as_str(), row.subject.as_str()))
                .or_default()
                .push(row);
        }
        Ok(limits
            .iter()
            .zip(measures(limits)?)
            .map(|(limit, measure)| {
                let row = index
                    .get(&(limit.rule_id.as_str(), limit.subject.as_str()))
                    .and_then(|rows| rows.iter().find(|row| limit.covers(&measure, row)));
                limit.balance(row.copied())
            })
            .collect())
    }

    /// Start new windows for a subject. Units already admitted still count
    /// towards the old ones. Returns whether there was a window to close.
    pub async fn reset_quota(&self, rule_id: &str, subject: &str, now_ms: i64) -> Result<bool> {
        use window::Column::*;
        let closed = window::Entity::update_many()
            .col_expr(Closed, Expr::value(true))
            .filter(RuleId.eq(rule_id))
            .filter(Subject.eq(subject))
            .filter(Closed.eq(false))
            .filter(EndsAtMs.is_null().or(EndsAtMs.gt(now_ms)))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(closed.rows_affected > 0)
    }

    /// Recompute the stored totals of a window from its movements.
    pub async fn reconcile_quota(&self, window_id: i64) -> Result<Option<Drift>> {
        use movement::Column::{Held, Used, WindowId};
        let tx = self.begin().await?;
        let Some(mut row) = window::Entity::find_by_id(window_id)
            .lock_exclusive()
            .one(&tx)
            .await
            .map_err(database)?
        else {
            return Ok(None);
        };
        let sums: Option<(Option<i64>, Option<i64>, Option<i64>)> = movement::Entity::find()
            .select_only()
            .expr(bigint(Used.sum()))
            .expr(bigint(Held.sum()))
            .expr(bigint(movement::Column::Pending.sum()))
            .filter(WindowId.eq(window_id))
            .into_tuple()
            .one(&tx)
            .await
            .map_err(database)?;
        let (used, held, pending) = sums.unwrap_or_default();
        row.pending = pending.unwrap_or_default();
        let held = held.unwrap_or(0);
        let used = if is_rolling(&row) {
            row.used
        } else {
            used.unwrap_or(0)
        };
        let drift = Drift {
            used: used - row.used,
            held: held - row.held,
        };
        (row.used, row.held) = (used, held);
        save(&tx, vec![row]).await?;
        tx.commit().await.map_err(database)?;
        Ok(Some(drift))
    }
}
