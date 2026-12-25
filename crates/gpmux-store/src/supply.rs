//! What providers report about their limits, and whether a credential can
//! serve a target. Locally counted limits are in the ledger.

mod cycles;
pub(crate) mod entity;
mod state;

pub use cycles::*;
pub use state::*;

use crate::{Result, Store, database, entity::credential};
use entity::{failure, history, reading, status};
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, JoinType, QueryFilter, QueryOrder,
    QuerySelect, Statement, TryInsertResult,
    sea_query::{Expr, OnConflict},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::Range,
};

const BATCH: usize = 1000;

const INVALIDATE: &str = "
INSERT INTO gpmux_supply_credentials (credential_id, invalid_version, invalid_reason)
SELECT id, version, $3 FROM gpmux_credentials
WHERE id = $1 AND version = $2 AND ciphertext IS NOT NULL
ON CONFLICT (credential_id) DO UPDATE SET
    invalid_version = excluded.invalid_version,
    invalid_reason = excluded.invalid_reason";

const CLAIM_CHECKS: &str = "
UPDATE gpmux_supply_readings SET
    check_at_ms = $1 + check_delay_ms,
    check_delay_ms = CASE WHEN check_delay_ms < 1800000 THEN check_delay_ms * 2 ELSE 3600000 END
WHERE check_at_ms <= $1
RETURNING subject";

const PRUNE: &str = "
DELETE FROM gpmux_supply_history WHERE (subject, kind, dimension, received_at_ms) IN (
    SELECT subject, kind, dimension, received_at_ms FROM gpmux_supply_history
    WHERE received_at_ms < $1
    LIMIT $2)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// As resolved when the request was sent, even if the binding changed since.
    pub subject: Subject,
    pub reading: Reading,
}

fn reading_row(subject: &str, state: &State) -> Result<reading::ActiveModel> {
    Ok(reading::Model {
        subject: subject.into(),
        kind: state.reading.kind.as_str().into(),
        dimension: state.reading.dimension.clone(),
        data: serde_json::to_string(&state.reading)?,
        conflict: state.conflict,
        recorded_at_ms: state.recorded_at_ms,
        check_at_ms: state.check_at_ms,
        check_delay_ms: state.check_delay_ms,
    }
    .into_active_model())
}

fn history_row(observation: &Observation) -> Result<history::ActiveModel> {
    let reading = &observation.reading;
    Ok(history::Model {
        subject: observation.subject.0.clone(),
        kind: reading.kind.as_str().into(),
        dimension: reading.dimension.clone(),
        received_at_ms: reading.received_at_ms,
        data: serde_json::to_string(reading)?,
    }
    .into_active_model())
}

fn from_row(row: &reading::Model) -> Result<State> {
    Ok(State {
        reading: serde_json::from_str(&row.data)?,
        conflict: row.conflict,
        check_at_ms: row.check_at_ms,
        check_delay_ms: row.check_delay_ms,
        recorded_at_ms: row.recorded_at_ms,
    })
}

impl Store {
    /// Attribute a credential to the account its limits belong to. The binding
    /// survives refreshed secrets; None removes it.
    pub async fn bind_account(&self, credential_id: &str, account: Option<&Subject>) -> Result<()> {
        status::Entity::insert(status::ActiveModel {
            credential_id: Set(credential_id.into()),
            account: Set(account.map(|account| account.0.clone())),
            ..Default::default()
        })
        .on_conflict(
            OnConflict::column(status::Column::CredentialId)
                .update_column(status::Column::Account)
                .to_owned(),
        )
        .exec_without_returning(&self.db)
        .await
        .map_err(database)?;
        Ok(())
    }

    /// Record that a secret was rejected for good. Returns false if `version`
    /// is no longer current. A new version is valid again.
    pub async fn invalidate_credential(
        &self,
        id: &str,
        version: i64,
        reason: &str,
    ) -> Result<bool> {
        let written = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                INVALIDATE,
                [id.into(), version.into(), reason.into()],
            ))
            .await
            .map_err(database)?;
        Ok(written.rows_affected() == 1)
    }

    /// Merge readings in any order and return the subjects that other
    /// instances should reload.
    pub async fn observe_supply(&self, observations: &[Observation]) -> Result<HashSet<Subject>> {
        let mut changed = HashSet::new();
        for batch in observations.chunks(BATCH) {
            changed.extend(loop {
                if let Some(changed) = self.try_observe(batch).await? {
                    break changed;
                }
            });
        }
        Ok(changed)
    }

    /// None if another instance created one of the rows first.
    async fn try_observe(&self, batch: &[Observation]) -> Result<Option<HashSet<Subject>>> {
        let tx = self.begin().await?;
        let subjects: BTreeSet<_> = batch.iter().map(|x| x.subject.as_str()).collect();
        let rows = reading::Entity::find()
            .filter(reading::Column::Subject.is_in(subjects))
            .order_by_asc(reading::Column::Subject)
            .order_by_asc(reading::Column::Kind)
            .order_by_asc(reading::Column::Dimension)
            .lock_exclusive()
            .all(&tx)
            .await
            .map_err(database)?;

        let mut groups: BTreeMap<_, Vec<&Observation>> = BTreeMap::new();
        for observation in batch {
            let reading = &observation.reading;
            groups
                .entry((
                    observation.subject.as_str(),
                    reading.kind.as_str(),
                    reading.dimension.as_str(),
                ))
                .or_default()
                .push(observation);
        }

        let (mut updated, mut created, mut notable) = (Vec::new(), Vec::new(), Vec::new());
        for row in &rows {
            let key = (&*row.subject, &*row.kind, &*row.dimension);
            let Some(group) = groups.remove(&key) else {
                continue;
            };
            let mut state = from_row(row)?;
            let mut dirty = false;
            for observation in group {
                let merged = state.merge(&observation.reading);
                dirty |= merged != Merged::Ignored;
                if merged == Merged::Notable {
                    notable.push(observation);
                }
            }
            if dirty {
                updated.push(reading_row(&row.subject, &state)?);
            }
        }
        for ((subject, ..), group) in groups {
            let mut state = State::new(group[0].reading.clone());
            notable.push(group[0]);
            for &observation in &group[1..] {
                if state.merge(&observation.reading) == Merged::Notable {
                    notable.push(observation);
                }
            }
            created.push(reading_row(subject, &state)?);
        }

        if !created.is_empty() {
            let expected = created.len() as u64;
            let inserted = reading::Entity::insert_many(created)
                .on_conflict_do_nothing()
                .exec_without_returning(&tx)
                .await
                .map_err(database)?;
            if !matches!(inserted, TryInsertResult::Inserted(n) if n == expected) {
                return Ok(None);
            }
        }
        if !updated.is_empty() {
            use reading::Column::*;
            reading::Entity::insert_many(updated)
                .on_conflict(
                    OnConflict::columns([Subject, Kind, Dimension])
                        .update_columns([Data, Conflict, RecordedAtMs, CheckAtMs, CheckDelayMs])
                        .to_owned(),
                )
                .exec_without_returning(&tx)
                .await
                .map_err(database)?;
        }
        if !notable.is_empty() {
            let rows = notable.iter().map(|x| history_row(x));
            history::Entity::insert_many(rows.collect::<Result<Vec<_>>>()?)
                .on_conflict_do_nothing()
                .exec_without_returning(&tx)
                .await
                .map_err(database)?;
        }
        cycles::track(&tx, &notable).await?;
        tx.commit().await.map_err(database)?;
        Ok(Some(notable.iter().map(|x| x.subject.clone()).collect()))
    }

    /// Count a transport or server failure. Failures of requests that were
    /// already running when the cooldown began do not extend it.
    pub async fn record_failure(
        &self,
        target: Target<'_>,
        sent_at_ms: i64,
        failed_at_ms: i64,
        policy: &CredentialPolicy,
    ) -> Result<()> {
        use failure::Column::*;
        use sea_orm::ExprTrait;
        let row = failure::Model {
            credential_id: target.credential_id.into(),
            operation: target.operation.into(),
            model: target.model.unwrap_or_default().into(),
            streak: 1,
            failed_at_ms,
        };
        let streak = Expr::col((failure::Entity, Streak));
        let last = Expr::col((failure::Entity, FailedAtMs));
        failure::Entity::insert(row.into_active_model())
            .on_conflict(
                OnConflict::columns([CredentialId, Operation, Model])
                    .value(Streak, streak.clone().add(1))
                    .update_column(FailedAtMs)
                    .action_and_where(
                        streak
                            .lt(i32::from(
                                policy.cooldown.unwrap_or_default().threshold.get(),
                            ))
                            .or(last.lte(sent_at_ms)),
                    )
                    .to_owned(),
            )
            .exec_without_returning(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }

    /// End a streak after a success. Only needed when
    /// [`TargetSupply::failure`] shows one. Returns false if a failure came
    /// after `sent_at_ms`.
    pub async fn clear_failures(&self, target: Target<'_>, sent_at_ms: i64) -> Result<bool> {
        let deleted = failure::Entity::delete_many()
            .filter(failure::Column::CredentialId.eq(target.credential_id))
            .filter(failure::Column::Operation.eq(target.operation))
            .filter(failure::Column::Model.eq(target.model.unwrap_or_default()))
            .filter(failure::Column::FailedAtMs.lte(sent_at_ms))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(deleted.rows_affected == 1)
    }

    /// Load everything needed to judge targets on these credentials.
    pub async fn supply(&self, credential_ids: &[&str]) -> Result<Supply> {
        let mut supply = Supply::default();
        for ids in credential_ids.chunks(BATCH) {
            self.load_credentials(ids, &mut supply).await?;
        }
        let subjects: HashSet<_> = supply
            .credentials
            .values()
            .flat_map(|x| [Some(&x.subject), x.account.as_ref()])
            .flatten()
            .map(Subject::as_str)
            .collect();
        for subjects in Vec::from_iter(subjects).chunks(BATCH) {
            let rows = reading::Entity::find()
                .filter(reading::Column::Subject.is_in(subjects.iter().copied()))
                .all(&self.db)
                .await
                .map_err(database)?;
            for row in rows {
                let state = from_row(&row)?;
                supply
                    .limits
                    .entry(Subject(row.subject))
                    .or_default()
                    .push(state);
            }
        }
        Ok(supply)
    }

    async fn load_credentials(&self, ids: &[&str], supply: &mut Supply) -> Result<()> {
        type Row = (String, i64, Option<String>, Option<i64>, Option<String>);
        let status = credential::Entity::belongs_to(status::Entity)
            .from(credential::Column::Id)
            .to(status::Column::CredentialId)
            .into();
        let rows: Vec<Row> = credential::Entity::find()
            .select_only()
            .columns([credential::Column::Id, credential::Column::Version])
            .columns([
                status::Column::Account,
                status::Column::InvalidVersion,
                status::Column::InvalidReason,
            ])
            .join(JoinType::LeftJoin, status)
            .filter(credential::Column::Id.is_in(ids.iter().copied()))
            .filter(credential::Column::Ciphertext.is_not_null())
            .into_tuple()
            .all(&self.db)
            .await
            .map_err(database)?;
        for (id, version, account, invalid_version, reason) in rows {
            let state = CredentialState {
                subject: Subject::credential(&id),
                account: account.map(Subject),
                invalid: reason.filter(|_| invalid_version == Some(version)),
                failures: Vec::new(),
            };
            supply.credentials.insert(id, state);
        }
        let rows = failure::Entity::find()
            .filter(failure::Column::CredentialId.is_in(ids.iter().copied()))
            .all(&self.db)
            .await
            .map_err(database)?;
        for row in rows {
            if let Some(credential) = supply.credentials.get_mut(&row.credential_id) {
                credential.failures.push(Failure {
                    operation: row.operation,
                    model: Some(row.model).filter(|model| !model.is_empty()),
                    streak: row.streak,
                    failed_at_ms: row.failed_at_ms,
                });
            }
        }
        Ok(())
    }

    /// Claim the subjects whose provider should be queried now. A claim backs
    /// off by itself, so a failed query needs no report and lifts no block.
    pub async fn claim_supply_checks(&self, now_ms: i64) -> Result<HashSet<Subject>> {
        self.db
            .query_all_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                CLAIM_CHECKS,
                [now_ms.into()],
            ))
            .await
            .map_err(database)?
            .iter()
            .map(|row| row.try_get("", "subject").map(Subject).map_err(database))
            .collect()
    }

    /// Readings received within `range_ms`, latest first. For the next page,
    /// end the range at the last `received_at_ms`.
    pub async fn supply_history(
        &self,
        subject: &Subject,
        kind: Kind,
        dimension: &str,
        range_ms: Range<i64>,
        limit: u64,
    ) -> Result<Vec<Reading>> {
        history::Entity::find()
            .filter(history::Column::Subject.eq(subject.as_str()))
            .filter(history::Column::Kind.eq(kind.as_str()))
            .filter(history::Column::Dimension.eq(dimension))
            .filter(history::Column::ReceivedAtMs.gte(range_ms.start))
            .filter(history::Column::ReceivedAtMs.lt(range_ms.end))
            .order_by_desc(history::Column::ReceivedAtMs)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(database)?
            .iter()
            .map(|row| Ok(serde_json::from_str(&row.data)?))
            .collect()
    }

    /// Delete old history in short transactions. Current readings stay.
    pub async fn prune_supply_history(&self, before_ms: i64) -> Result<u64> {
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
            if deleted < BATCH as u64 {
                return Ok(total);
            }
        }
    }
}
