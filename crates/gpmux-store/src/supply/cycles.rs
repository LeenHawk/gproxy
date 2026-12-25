//! The periods of a credential's allowances and what was spent in each. A
//! period opens with the first reading that belongs to it and closes when the
//! vendor reports a later reset.
use super::{End, Kind, Level, Models, Observation, entity::cycle};
use crate::{
    Result, Store, database,
    ledger::{self, LedgerAccess, LedgerQuery},
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait,
    IntoActiveModel, QueryFilter, QueryOrder, QuerySelect,
};
use serde::Serialize;
use std::collections::BTreeMap;

/// Vendors round their reset times.
const DRIFT_MS: u64 = 300_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AllowanceCycle"))]
pub struct Cycle {
    pub id: String,
    /// The credential may have been deleted since.
    pub credential_id: String,
    pub dimension: String,
    pub models: Models,
    pub starts_at_ms: i64,
    /// When the vendor announced the reset.
    pub ends_at_ms: Option<i64>,
    /// None for the present cycle.
    pub closed_at_ms: Option<i64>,
    /// `first_use`, `rollover`, `server_reset` or `manual_reset`.
    pub opened_by: String,
    /// The start was worked out by the gateway instead of reported.
    pub estimated: bool,
    /// The last reported share, in millionths.
    pub used: Option<i64>,
    pub used_at_ms: Option<i64>,
    /// In billionths, by currency.
    pub cost: BTreeMap<String, i64>,
}

/// A cycle recorded by another system.
#[derive(Debug, Clone)]
pub struct ImportedCycle {
    pub id: String,
    pub credential_id: String,
    pub dimension: String,
    pub models: Models,
    pub starts_at_ms: i64,
    pub ends_at_ms: Option<i64>,
    pub closed_at_ms: Option<i64>,
    pub opened_by: String,
    pub estimated: bool,
    pub used: Option<i64>,
    pub used_at_ms: Option<i64>,
    pub cost_nanos: i64,
    /// Costs in the ledger from here on are added to `cost_nanos`.
    pub counted_from_ms: i64,
}

/// Move the open cycle of each limit along with its new readings.
pub(super) async fn track(db: &impl ConnectionTrait, observations: &[&Observation]) -> Result<()> {
    let mut ordered: Vec<_> = observations
        .iter()
        .filter(|seen| seen.reading.kind == Kind::Allowance)
        .filter_map(|seen| Some((seen.subject.credential_id()?, &seen.reading)))
        .collect();
    ordered.sort_by_key(|(_, reading)| reading.received_at_ms);
    for (credential, reading) in ordered {
        let now = reading.received_at_ms;
        let open = cycle::Entity::find()
            .filter(cycle::Column::CredentialId.eq(credential))
            .filter(cycle::Column::Dimension.eq(&reading.dimension))
            .filter(cycle::Column::ClosedAtMs.is_null())
            .order_by_desc(cycle::Column::StartsAtMs)
            .one(db)
            .await
            .map_err(database)?;
        let Some(End::Resets(ends)) = reading.end else {
            // The operator had the vendor reset the limit.
            if let Some(open) = open
                && reading.level == Level::Unknown
                && reading.exhausted == Some(false)
            {
                close(db, open, now).await?;
            }
            continue;
        };
        if ends <= now {
            continue;
        }
        let used = reading.used_share().map(i64::from);
        let length = reading.window_secs.and_then(|n| i64::try_from(n).ok());
        let starts = length.map(|secs| ends.saturating_sub(secs.saturating_mul(1000)));
        let mut opened_by = "first_use";
        if let Some(open) = open {
            if open.used_at_ms.is_some_and(|at| at > now) {
                continue;
            }
            let near = open
                .ends_at_ms
                .is_none_or(|known| known.abs_diff(ends) <= DRIFT_MS);
            // The reset of an unused window moves with the clock.
            let idle = open.used == Some(0) && open.ends_at_ms.is_some_and(|known| known > now);
            if near || idle {
                let mut row = open.into_active_model();
                if idle && !near {
                    row.starts_at_ms = Set(starts.unwrap_or(now));
                    row.counted_from_ms = Set(starts.unwrap_or(now));
                }
                row.ends_at_ms = Set(Some(ends));
                row.used = Set(used);
                row.used_at_ms = Set(Some(now));
                row.models = Set(serde_json::to_string(&reading.scope.models)?);
                row.update(db).await.map_err(database)?;
                continue;
            }
            let due = open.ends_at_ms.unwrap_or(now);
            opened_by = if due <= now + DRIFT_MS as i64 {
                "rollover"
            } else {
                "server_reset"
            };
            close(db, open, due.min(now)).await?;
        } else if closed_early(db, credential, &reading.dimension, now).await? {
            opened_by = "manual_reset";
        }
        let starts_at_ms = starts.unwrap_or(now).min(now);
        let row = cycle::Model {
            id: format!("{credential}/{}/{ends}", reading.dimension),
            credential_id: credential.into(),
            dimension: reading.dimension.clone(),
            models: serde_json::to_string(&reading.scope.models)?,
            starts_at_ms,
            ends_at_ms: Some(ends),
            closed_at_ms: None,
            opened_by: opened_by.into(),
            estimated: starts.is_none(),
            used,
            used_at_ms: Some(now),
            carried_nanos: 0,
            counted_from_ms: starts_at_ms,
        };
        cycle::Entity::insert(row.into_active_model())
            .on_conflict_do_nothing()
            .exec_without_returning(db)
            .await
            .map_err(database)?;
    }
    Ok(())
}

async fn close(db: &impl ConnectionTrait, open: cycle::Model, at: i64) -> Result<()> {
    let at = at.max(open.starts_at_ms);
    let mut row = open.into_active_model();
    row.closed_at_ms = Set(Some(at));
    row.update(db).await.map_err(database)?;
    Ok(())
}

/// Whether the previous cycle was closed before its reset was due.
async fn closed_early(
    db: &impl ConnectionTrait,
    credential: &str,
    dimension: &str,
    now: i64,
) -> Result<bool> {
    let last = cycle::Entity::find()
        .filter(cycle::Column::CredentialId.eq(credential))
        .filter(cycle::Column::Dimension.eq(dimension))
        .order_by_desc(cycle::Column::ClosedAtMs)
        .one(db)
        .await
        .map_err(database)?;
    Ok(last.is_some_and(|last| last.ends_at_ms.is_some_and(|ends| ends > now)))
}

impl Store {
    /// Cycles with the latest start first. For the next page, pass the start
    /// and ID of the last one.
    pub async fn supply_cycles(
        &self,
        credential_id: Option<&str>,
        before: Option<(i64, &str)>,
        limit: u64,
        now_ms: i64,
    ) -> Result<Vec<Cycle>> {
        use cycle::Column::{CredentialId, Id, StartsAtMs};
        let mut query = cycle::Entity::find();
        if let Some(id) = credential_id {
            query = query.filter(CredentialId.eq(id));
        }
        if let Some((starts, id)) = before {
            query = query.filter(
                Condition::any()
                    .add(StartsAtMs.lt(starts))
                    .add(Condition::all().add(StartsAtMs.eq(starts)).add(Id.lt(id))),
            );
        }
        let rows = query
            .order_by_desc(StartsAtMs)
            .order_by_desc(Id)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(database)?;
        let mut cycles = Vec::with_capacity(rows.len());
        for row in rows {
            let models: Models = serde_json::from_str(&row.models)?;
            // A vendor that never answers again leaves the last cycle open.
            let until = row
                .closed_at_ms
                .or(row.ends_at_ms)
                .map_or(now_ms, |end| end.min(now_ms));
            let mut cost = BTreeMap::new();
            if row.carried_nanos != 0 {
                cost.insert("USD".to_owned(), row.carried_nanos);
            }
            if row.counted_from_ms < until {
                let ids = [row.credential_id.as_str()];
                let query = LedgerQuery {
                    side: ledger::Side::Cost,
                    credentials: Some(&ids),
                    from_ms: Some(row.counted_from_ms),
                    until_ms: Some(until),
                    ..Default::default()
                };
                let by = (models != Models::All).then_some(ledger::Dimension::Model);
                let stats = self
                    .ledger_stats(LedgerAccess::Operator, &query, by)
                    .await?;
                for stats in stats {
                    if by.is_some() && !models.cover(stats.key.as_deref()) {
                        continue;
                    }
                    for (currency, spent) in stats.amounts {
                        *cost.entry(currency).or_default() +=
                            spent.confirmed + spent.contract + spent.estimated + spent.adjusted;
                    }
                }
            }
            cycles.push(Cycle {
                id: row.id,
                credential_id: row.credential_id,
                dimension: row.dimension,
                models,
                starts_at_ms: row.starts_at_ms,
                ends_at_ms: row.ends_at_ms,
                closed_at_ms: row
                    .closed_at_ms
                    .or(row.ends_at_ms.filter(|ends| *ends <= now_ms)),
                opened_by: row.opened_by,
                estimated: row.estimated,
                used: row.used,
                used_at_ms: row.used_at_ms,
                cost,
            });
        }
        Ok(cycles)
    }

    /// Add cycles from another system. Known IDs are kept as they are.
    pub async fn import_cycles(&self, cycles: Vec<ImportedCycle>) -> Result<()> {
        let mut rows = Vec::with_capacity(cycles.len());
        for item in cycles {
            rows.push(
                cycle::Model {
                    id: item.id,
                    credential_id: item.credential_id,
                    dimension: item.dimension,
                    models: serde_json::to_string(&item.models)?,
                    starts_at_ms: item.starts_at_ms,
                    ends_at_ms: item.ends_at_ms,
                    closed_at_ms: item.closed_at_ms,
                    opened_by: item.opened_by,
                    estimated: item.estimated,
                    used: item.used,
                    used_at_ms: item.used_at_ms,
                    carried_nanos: item.cost_nanos,
                    counted_from_ms: item.counted_from_ms,
                }
                .into_active_model(),
            );
        }
        for batch in rows.chunks(500) {
            cycle::Entity::insert_many(batch.to_vec())
                .on_conflict_do_nothing()
                .exec_without_returning(&self.db)
                .await
                .map_err(database)?;
        }
        Ok(())
    }
}
