use super::{
    entity::{Basis, Outcome, State, claim, unit},
    quota::{self, Balance, Limit, Measure},
};
use crate::{Error, Result, Store, UsageRecord, database, insert_new, usage};
use gyrcora_billing::{Access, Identity, pricing::Tariff};
use gyrcora_metering::Metric;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait,
    QueryFilter, QuerySelect, Statement, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, cmp::Ordering, collections::BTreeMap};

/// The price selected before dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerQuote"))]
pub struct Quote {
    pub rule_id: String,
    pub tariff: Tariff,
}

/// One upstream dispatch.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub id: String,
    /// The request of the caller, the same for its retries.
    pub call_id: Option<String>,
    pub identity: Option<Identity>,
    /// The attempt this one was derived from.
    pub parent_id: Option<String>,
    /// Such as `primary`, `retry` or `tool`.
    pub purpose: String,
    pub provider: String,
    pub credential_id: String,
    pub account_id: Option<String>,
    /// The public model the caller asked for.
    pub product: Option<String>,
    pub model: Option<String>,
    pub operation: String,
    /// None if the work has no price.
    pub quote: Option<Quote>,
    pub dispatched_at_ms: i64,
    /// An upstream job or response ID, qualified with its namespace.
    pub claim: Option<String>,
    pub limits: Vec<Limit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission<'a> {
    Opened,
    /// The same work was registered before. Do not dispatch it again.
    Existing,
    /// The claim belongs to this older unit. Nothing was registered.
    Claimed(String),
    /// Nothing was registered.
    Refused(Vec<Balance<'a>>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Charge {
    Free,
    Amount {
        currency: String,
        nanos: i64,
        basis: Basis,
    },
}

/// One observation of a unit. All values are totals, never increments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settlement {
    /// Orders observations. Complete evidence replaces partial evidence, then
    /// the higher version wins, whatever the order of arrival.
    pub version: i64,
    /// Whether this is final.
    pub complete: bool,
    pub outcome: Outcome,
    /// None if the amount is unknown. State a free unit with [`Charge::Free`].
    pub charge: Option<Charge>,
}

/// The current state of an attempt.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerUnit"))]
pub struct Unit {
    pub id: String,
    pub call_id: Option<String>,
    pub parent_id: Option<String>,
    pub purpose: String,
    pub identity: Option<Identity>,
    pub provider: String,
    pub credential_id: String,
    pub account_id: Option<String>,
    pub product: Option<String>,
    pub model: Option<String>,
    pub operation: String,
    pub quote: Option<Quote>,
    pub limits: Vec<Limit>,
    pub opened_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub state: State,
    pub outcome: Option<Outcome>,
    pub note: Option<String>,
    pub currency: Option<String>,
    pub nanos: i64,
    pub basis: Option<Basis>,
}

/// What is stored as JSON because no query filters by it.
#[derive(Serialize, Deserialize)]
struct Data<'a> {
    parent_id: Cow<'a, Option<String>>,
    tariff: Option<Cow<'a, Tariff>>,
    limits: Cow<'a, [Limit]>,
}

impl Unit {
    /// Restore the immutable inputs needed to settle a delayed result.
    pub fn into_attempt(self) -> Attempt {
        Attempt {
            id: self.id,
            call_id: self.call_id,
            identity: self.identity,
            parent_id: self.parent_id,
            purpose: self.purpose,
            provider: self.provider,
            credential_id: self.credential_id,
            account_id: self.account_id,
            product: self.product,
            model: self.model,
            operation: self.operation,
            quote: self.quote,
            dispatched_at_ms: self.opened_at_ms,
            claim: None,
            limits: self.limits,
        }
    }

    pub(super) fn from_row(row: unit::Model) -> Result<Self> {
        let data: Data<'static> = serde_json::from_str(&row.data)?;
        let access = match (row.grant_id, row.client_id, row.key_id) {
            (Some(id), Some(client_id), key_id) => Access::Grant {
                id,
                client_id,
                key_id,
            },
            (_, _, Some(id)) => Access::Key(id),
            _ => Access::Session,
        };
        Ok(Self {
            id: row.id,
            call_id: row.call_id,
            parent_id: data.parent_id.into_owned(),
            purpose: row.purpose,
            identity: row.user_id.map(|user_id| Identity {
                user_id,
                organization_id: row.organization_id,
                access,
            }),
            provider: row.provider,
            credential_id: row.credential_id,
            account_id: row.account_id,
            product: row.product,
            model: row.model,
            operation: row.operation,
            quote: row
                .price_rule
                .zip(data.tariff)
                .map(|(rule_id, tariff)| Quote {
                    rule_id,
                    tariff: tariff.into_owned(),
                }),
            limits: data.limits.into_owned(),
            opened_at_ms: row.opened_at_ms,
            finished_at_ms: row.finished_at_ms,
            state: row.state,
            outcome: row.outcome,
            note: row.note,
            currency: row.currency,
            nanos: row.nanos,
            basis: row.basis,
        })
    }
}

fn opening(attempt: &Attempt) -> Result<unit::Model> {
    let identity = attempt.identity.as_ref();
    let (grant_id, client_id) = match identity.map(|identity| &identity.access) {
        Some(Access::Grant { id, client_id, .. }) => (Some(id.clone()), Some(client_id.clone())),
        _ => (None, None),
    };
    let quote = attempt.quote.as_ref();
    Ok(unit::Model {
        id: attempt.id.clone(),
        call_id: attempt.call_id.clone(),
        connection_id: None,
        user_id: identity.map(|identity| identity.user_id.clone()),
        organization_id: identity.and_then(|identity| identity.organization_id.clone()),
        grant_id,
        client_id,
        key_id: identity.and_then(|identity| identity.key_id().map(str::to_owned)),
        provider: attempt.provider.clone(),
        credential_id: attempt.credential_id.clone(),
        account_id: attempt.account_id.clone(),
        product: attempt.product.clone(),
        model: attempt.model.clone(),
        operation: attempt.operation.clone(),
        purpose: attempt.purpose.clone(),
        price_rule: quote.map(|quote| quote.rule_id.clone()),
        opened_at_ms: attempt.dispatched_at_ms,
        data: serde_json::to_string(&Data {
            parent_id: Cow::Borrowed(&attempt.parent_id),
            tariff: quote.map(|quote| Cow::Borrowed(&quote.tariff)),
            limits: Cow::Borrowed(&attempt.limits),
        })?,
        state: State::Open,
        outcome: None,
        note: None,
        finished_at_ms: None,
        touched_at_ms: attempt.dispatched_at_ms,
        currency: None,
        nanos: 0,
        basis: None,
        quantities: "{}".into(),
        usage: None,
        evidence_complete: false,
        evidence_version: None,
        revision: 0,
    })
}

/// Whether both rows were opened for the same work.
fn same(a: &unit::Model, b: &unit::Model) -> bool {
    a.data == b.data
        && a.call_id == b.call_id
        && a.user_id == b.user_id
        && a.organization_id == b.organization_id
        && a.key_id == b.key_id
        && a.grant_id == b.grant_id
        && a.provider == b.provider
        && a.credential_id == b.credential_id
        && a.model == b.model
        && a.operation == b.operation
        && a.opened_at_ms == b.opened_at_ms
}

async fn lock(tx: &DatabaseTransaction, id: &str) -> Result<Option<unit::Model>> {
    unit::Entity::find_by_id(id)
        .lock_exclusive()
        .one(tx)
        .await
        .map_err(database)
}

/// Write back what changes after a unit was opened.
async fn update(tx: &DatabaseTransaction, row: &unit::Model) -> Result<()> {
    unit::Entity::update_many()
        .set(unit::ActiveModel {
            state: Set(row.state),
            outcome: Set(row.outcome),
            note: Set(row.note.clone()),
            finished_at_ms: Set(row.finished_at_ms),
            touched_at_ms: Set(row.touched_at_ms),
            currency: Set(row.currency.clone()),
            nanos: Set(row.nanos),
            basis: Set(row.basis),
            connection_id: Set(row.connection_id.clone()),
            quantities: Set(row.quantities.clone()),
            usage: Set(row.usage.clone()),
            evidence_complete: Set(row.evidence_complete),
            evidence_version: Set(row.evidence_version),
            revision: Set(row.revision),
            ..Default::default()
        })
        .filter(unit::Column::Id.eq(row.id.as_str()))
        .exec(tx)
        .await
        .map_err(database)?;
    Ok(())
}

impl Store {
    /// Register work just before it is sent and bind it to its limits, in one
    /// transaction. A replay cancels the entire admission. Fails with
    /// [`Error::Conflict`] if the ID holds other work.
    pub async fn admit<'a>(&self, attempt: &'a Attempt) -> Result<Admission<'a>> {
        let row = opening(attempt)?;
        let tx = self.begin().await?;
        if !insert_new(&tx, row.clone()).await? {
            let stored = lock(&tx, &row.id).await?;
            return if stored.is_some_and(|stored| same(&stored, &row)) {
                Ok(Admission::Existing)
            } else {
                Err(Error::Conflict)
            };
        }
        if let Some(key) = &attempt.claim {
            let owner = take_claim(&tx, &row.id, key).await?;
            if owner != row.id {
                return Ok(Admission::Claimed(owner));
            }
        }
        let refused = quota::bind(&tx, &row, &attempt.limits).await?;
        if !refused.is_empty() {
            return Ok(Admission::Refused(refused));
        }
        tx.commit().await.map_err(database)?;
        Ok(Admission::Opened)
    }

    /// Confirm that an attempt reached the upstream.
    pub async fn mark_sent(&self, attempt_id: &str, now_ms: i64) -> Result<bool> {
        let updated = unit::Entity::update_many()
            .col_expr(unit::Column::State, Expr::value(State::Sent))
            .col_expr(unit::Column::TouchedAtMs, Expr::value(now_ms))
            .filter(unit::Column::Id.eq(attempt_id))
            .filter(unit::Column::State.eq(State::Open))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(updated.rows_affected == 1)
    }

    /// Give up on work whose result cannot be found out. It can still be settled.
    pub async fn mark_unknown(&self, id: &str, note: &str, now_ms: i64) -> Result<bool> {
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, id).await? else {
            return Ok(false);
        };
        if !matches!(unit.state, State::Open | State::Sent) {
            return Ok(false);
        }
        unit.revision += 1;
        quota::post(&tx, &unit, now_ms, Some(true), |_| 0).await?;
        unit.state = State::Unknown;
        unit.note = Some(note.to_owned());
        unit.touched_at_ms = now_ms;
        update(&tx, &unit).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    /// Close a unit that was certainly never sent. Returns false, changing
    /// nothing, once it was sent or settled.
    pub async fn release(&self, id: &str, now_ms: i64) -> Result<bool> {
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, id).await? else {
            return Ok(false);
        };
        if unit.state != State::Open {
            return Ok(false);
        }
        unit.revision += 1;
        unit.state = State::Released;
        unit.touched_at_ms = now_ms;
        update(&tx, &unit).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    /// Bind an external ID to a unit and return the unit that owns it, which is
    /// another one if it was bound before.
    pub async fn claim(&self, id: &str, key: &str) -> Result<String> {
        take_claim(&self.db, id, key).await
    }

    pub async fn claimed(&self, key: &str) -> Result<Option<String>> {
        let row = claim::Entity::find_by_id(key)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.map(|row| row.unit_id))
    }

    /// Keep the usage of work that is still running upstream. A later settlement
    /// replaces it.
    pub async fn observe(&self, usage: &UsageRecord) -> Result<()> {
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, &usage.id).await? else {
            return Err(Error::Conflict);
        };
        if unit.evidence_version.is_none() {
            usage::project(&mut unit, usage)?;
            update(&tx, &unit).await?;
            tx.commit().await.map_err(database)?;
        }
        Ok(())
    }

    /// Post one observation: its usage and the change of the unit and its
    /// windows, in one transaction. Posting it again changes nothing. Returns
    /// false if the unit was never admitted.
    pub async fn settle(
        &self,
        settlement: &Settlement,
        usage: &UsageRecord,
        now_ms: i64,
    ) -> Result<bool> {
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, &usage.id).await? else {
            return Ok(false);
        };
        if unit.state == State::Released {
            return Err(Error::Conflict);
        }
        let (currency, nanos, basis) = match &settlement.charge {
            None => (None, 0, None),
            Some(Charge::Free) => (None, 0, Some(Basis::Free)),
            Some(Charge::Amount {
                currency,
                nanos,
                basis,
            }) => (Some(currency), *nanos, Some(*basis)),
        };
        // Nothing of an unsettled unit was counted yet.
        let counted = unit.evidence_version.is_some();
        let old: BTreeMap<Metric, u64> = match counted {
            true => serde_json::from_str(&unit.quantities)?,
            false => BTreeMap::new(),
        };
        let new = &usage.usage.quantities;
        // An amount already posted cannot move to another currency.
        let foreign = unit.nanos != 0
            && currency.is_some_and(|currency| unit.currency.as_ref() != Some(currency));
        let rank = (settlement.complete, settlement.version);
        let order = unit
            .evidence_version
            .map(|version| rank.cmp(&(unit.evidence_complete, version)));
        let repeated = order == Some(Ordering::Equal)
            && !foreign
            && old == *new
            && unit.nanos == nanos
            && unit.basis == basis
            && unit.outcome == Some(settlement.outcome);
        if order == Some(Ordering::Less) || repeated {
            return Ok(true);
        }
        unit.revision += 1;
        if order == Some(Ordering::Equal) || foreign {
            quota::post(&tx, &unit, now_ms, Some(true), |_| 0).await?;
            unit.state = State::Unknown;
            unit.note = Some("conflicting evidence".to_owned());
        } else {
            if unit.user_id != usage.identity.user_id
                || unit.organization_id != usage.identity.organization_id
                || unit.key_id != usage.identity.key_id
                || unit.grant_id != usage.identity.grant_id
                || unit.provider != usage.provider
                || unit.credential_id != usage.credential_id
            {
                return Err(Error::Conflict);
            }
            let count = |quantities: &BTreeMap<Metric, u64>, metric: &Metric| {
                let count = quantities.get(metric).copied().unwrap_or(0);
                i64::try_from(count).unwrap_or(i64::MAX)
            };
            let pending = !settlement.complete || basis.is_none();
            quota::post(&tx, &unit, now_ms, Some(pending), |measure| {
                let (before, after) = match measure {
                    Measure::Money(money) => (
                        match unit.currency.as_ref() == Some(money) {
                            true => unit.nanos,
                            false => 0,
                        },
                        match currency == Some(money) {
                            true => nanos,
                            false => 0,
                        },
                    ),
                    Measure::Quantity(Metric::Requests) => (i64::from(counted), 1),
                    Measure::Quantity(metric) => (count(&old, metric), count(new, metric)),
                };
                after.saturating_sub(before)
            })
            .await?;
            unit.state = match settlement.complete {
                true => State::Settled,
                false => State::Sent,
            };
            unit.note = None;
            unit.outcome = Some(settlement.outcome);
            usage::project(&mut unit, usage)?;
            if let Some(currency) = currency {
                unit.currency = Some(currency.clone());
            }
            unit.nanos = nanos;
            unit.basis = basis;
            (unit.evidence_complete, unit.evidence_version) = (rank.0, Some(rank.1));
        }
        unit.touched_at_ms = now_ms;
        update(&tx, &unit).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    pub async fn ledger_unit(&self, id: &str) -> Result<Option<Unit>> {
        unit::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(database)?
            .map(Unit::from_row)
            .transpose()
    }

    /// Show that long-running work is alive, so recovery leaves it alone.
    pub async fn touch(&self, id: &str, now_ms: i64) -> Result<()> {
        unit::Entity::update_many()
            .col_expr(unit::Column::TouchedAtMs, Expr::value(now_ms))
            .filter(unit::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }

    /// Take unfinished units not touched since `stale_before_ms`, oldest first.
    /// They are touched, so other instances skip them until they are stale
    /// again. Settle them from upstream evidence, or mark them unknown. Never
    /// send them again.
    pub async fn unfinished(
        &self,
        stale_before_ms: i64,
        now_ms: i64,
        limit: u64,
    ) -> Result<Vec<Unit>> {
        let backend = self.db.get_database_backend();
        let skip = match backend {
            DbBackend::Postgres => "FOR UPDATE SKIP LOCKED",
            _ => "",
        };
        let sql = format!(
            "UPDATE gyrcora_ledger_units SET touched_at_ms = $1
             WHERE id IN (
                 SELECT id FROM gyrcora_ledger_units
                 WHERE state IN ('open', 'sent') AND touched_at_ms < $2
                 ORDER BY touched_at_ms LIMIT $3 {skip})
             RETURNING *"
        );
        let values = [now_ms.into(), stale_before_ms.into(), (limit as i64).into()];
        unit::Entity::find()
            .from_raw_sql(Statement::from_sql_and_values(backend, sql, values))
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(Unit::from_row)
            .collect()
    }

    /// Delete finished units last changed before `before_ms` with their claims,
    /// and windows that ended by then. Units stay while they count towards a
    /// window that is still running.
    pub async fn prune_ledger(&self, before_ms: i64) -> Result<u64> {
        const BATCH: u64 = 1000;
        const UNITS: &str = "
DELETE FROM gyrcora_ledger_units WHERE id IN (
    SELECT u.id FROM gyrcora_ledger_units u
    WHERE u.touched_at_ms < $1 AND u.state IN ('settled', 'released')
      AND NOT EXISTS (
          SELECT 1 FROM gyrcora_ledger_movements m JOIN gyrcora_ledger_windows w ON w.id = m.window_id
          WHERE m.unit_id = u.id
            AND COALESCE(w.ends_at_ms, m.at_ms + w.length_ms, $1) >= $1)
    LIMIT $2)";
        const WINDOWS: &str = "
DELETE FROM gyrcora_ledger_windows
WHERE ends_at_ms < $1 AND NOT EXISTS (
    SELECT 1 FROM gyrcora_ledger_movements m WHERE m.window_id = gyrcora_ledger_windows.id)";
        let backend = self.db.get_database_backend();
        let mut total = 0;
        loop {
            let values = [before_ms.into(), (BATCH as i64).into()];
            let deleted = self
                .db
                .execute_raw(Statement::from_sql_and_values(backend, UNITS, values))
                .await
                .map_err(database)?
                .rows_affected();
            total += deleted;
            if deleted < BATCH {
                break;
            }
        }
        self.db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                WINDOWS,
                [before_ms.into()],
            ))
            .await
            .map_err(database)?;
        Ok(total)
    }
}

async fn take_claim(db: &impl ConnectionTrait, unit_id: &str, key: &str) -> Result<String> {
    let row = claim::Model {
        key: key.to_owned(),
        unit_id: unit_id.to_owned(),
    };
    if insert_new(db, row).await? {
        return Ok(unit_id.to_owned());
    }
    let owner = claim::Entity::find_by_id(key)
        .one(db)
        .await
        .map_err(database)?;
    Ok(owner.ok_or(Error::Conflict)?.unit_id)
}
