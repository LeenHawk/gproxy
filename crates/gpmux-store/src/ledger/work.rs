use super::{
    entity::{Basis, Effect, Outcome, Side, State, claim, entry, group_set, quantity, unit},
    quota::{self, Balance, Change, Limit, Measure},
};
use crate::{Error, Result, Store, UsageRecord, database, insert_new};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use gpmux_billing::{Access, Identity};
use gpmux_metering::Metric;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait,
    IntoActiveModel, QueryFilter, QuerySelect, Statement, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::BTreeMap};

/// The groups each participant belonged to when the unit was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerGroups"))]
pub struct Groups {
    pub users: Vec<String>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
}

/// The price fixed before dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerQuote"))]
pub struct Quote {
    pub rule_id: String,
    /// The book and version, unless the rule names a price itself.
    pub book: Option<(String, i64)>,
    /// Whatever else is needed to calculate the amount again.
    pub terms: Value,
}

/// A logical request of a caller.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Stable across internal retries.
    pub id: String,
    pub identity: Identity,
    pub product: Option<String>,
    pub operation: String,
    /// The provider the price was quoted for.
    pub provider: Option<String>,
    pub groups: Groups,
    pub quote: Option<Quote>,
    pub admitted_at_ms: i64,
    /// An idempotency key, qualified with its scope and operation.
    pub claim: Option<String>,
    pub limits: Vec<Limit>,
    /// Kept as evidence and shown to whoever may read the call.
    pub details: Value,
}

/// One upstream dispatch.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub id: String,
    /// None for traffic of the operator, such as health checks.
    pub call_id: Option<String>,
    pub identity: Option<Identity>,
    /// The attempt this one was derived from.
    pub parent_id: Option<String>,
    /// Such as `primary`, `retry` or `tool`.
    pub purpose: String,
    pub provider: String,
    pub credential_id: String,
    pub account_id: Option<String>,
    pub model: Option<String>,
    pub operation: String,
    pub groups: Groups,
    pub quote: Option<Quote>,
    pub dispatched_at_ms: i64,
    /// An upstream job or response ID, qualified with its namespace.
    pub claim: Option<String>,
    pub limits: Vec<Limit>,
    pub details: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission<'a> {
    Opened,
    /// The same work was registered before. Do not dispatch it again.
    Existing,
    /// The claim belongs to this older unit. Nothing was registered.
    Claimed(String),
    /// Nothing was registered or reserved.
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
    /// The same when the observation is delivered again.
    pub observation_id: String,
    /// Orders observations. Complete evidence replaces partial evidence, then
    /// the higher version wins, whatever the order of arrival.
    pub version: i64,
    /// Whether this is final. Reservations are held until then.
    pub complete: bool,
    pub outcome: Outcome,
    pub finished_at_ms: i64,
    /// None if the amount is unknown. State a free unit with [`Charge::Free`].
    pub charge: Option<Charge>,
    /// Once complete, an absent quantity counts as zero towards quotas.
    pub quantities: BTreeMap<Metric, u64>,
    /// The calculation: components, prices, discounts and rounding.
    pub components: Value,
}

/// A manual correction. It is kept when newer evidence arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adjustment {
    pub id: String,
    pub currency: String,
    pub nanos: i64,
    /// Whether the difference is also taken from, or returned to, the windows.
    pub affects_quota: bool,
    pub author: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub revision: i64,
    pub effect: Effect,
    /// The difference posted by this entry.
    pub nanos: i64,
    /// The entry already existed. Its window changes are not repeated.
    pub duplicate: bool,
    pub windows: Vec<Change>,
}

/// The current state of a call or an attempt.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerUnit"))]
pub struct Unit {
    pub side: Side,
    pub id: String,
    pub call_id: Option<String>,
    pub parent_id: Option<String>,
    pub purpose: Option<String>,
    pub identity: Option<Identity>,
    pub provider: Option<String>,
    pub credential_id: Option<String>,
    pub account_id: Option<String>,
    /// The product of a call, the upstream model of an attempt.
    pub model: Option<String>,
    pub operation: String,
    pub groups: Groups,
    pub quote: Option<Quote>,
    pub limits: Vec<Limit>,
    pub details: Value,
    pub opened_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub state: State,
    pub outcome: Option<Outcome>,
    pub note: Option<String>,
    pub currency: Option<String>,
    pub settled_nanos: i64,
    pub adjusted_nanos: i64,
    pub basis: Option<Basis>,
    pub revision: i64,
}

/// What is stored as JSON because no query filters by it.
#[derive(Serialize, Deserialize)]
struct Data<'a> {
    parent_id: Cow<'a, Option<String>>,
    groups: Cow<'a, Groups>,
    quote: Cow<'a, Option<Quote>>,
    limits: Cow<'a, [Limit]>,
    details: Cow<'a, Value>,
}

impl Unit {
    /// Restore the immutable inputs needed to reconcile a delayed result.
    pub fn into_call(self) -> Result<Call> {
        if self.side != Side::Sale {
            return Err(Error::Conflict);
        }
        Ok(Call {
            id: self.id,
            identity: self.identity.ok_or(Error::Conflict)?,
            product: self.model,
            operation: self.operation,
            provider: self.provider,
            groups: self.groups,
            quote: self.quote,
            admitted_at_ms: self.opened_at_ms,
            claim: None,
            limits: self.limits,
            details: self.details,
        })
    }

    pub fn into_attempt(self) -> Result<Attempt> {
        if self.side != Side::Cost {
            return Err(Error::Conflict);
        }
        Ok(Attempt {
            id: self.id,
            call_id: self.call_id,
            identity: self.identity,
            parent_id: self.parent_id,
            purpose: self.purpose.ok_or(Error::Conflict)?,
            provider: self.provider.ok_or(Error::Conflict)?,
            credential_id: self.credential_id.ok_or(Error::Conflict)?,
            account_id: self.account_id,
            model: self.model,
            operation: self.operation,
            groups: self.groups,
            quote: self.quote,
            dispatched_at_ms: self.opened_at_ms,
            claim: None,
            limits: self.limits,
            details: self.details,
        })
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
            side: row.side,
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
            model: row.model,
            operation: row.operation,
            groups: data.groups.into_owned(),
            quote: data.quote.into_owned(),
            limits: data.limits.into_owned(),
            details: data.details.into_owned(),
            opened_at_ms: row.opened_at_ms,
            finished_at_ms: row.finished_at_ms,
            state: row.state,
            outcome: row.outcome,
            note: row.note,
            currency: row.currency,
            settled_nanos: row.settled_nanos,
            adjusted_nanos: row.adjusted_nanos,
            basis: row.basis,
            revision: row.revision,
        })
    }
}

/// A unit about to be stored.
struct Opening<'a> {
    row: unit::Model,
    sets: Vec<group_set::Model>,
    claim: Option<&'a str>,
    limits: &'a [Limit],
}

impl<'a> Opening<'a> {
    fn call(call: &'a Call) -> Result<Self> {
        let (mut row, sets) = blank(
            Side::Sale,
            &call.id,
            Some(&call.identity),
            &call.operation,
            call.admitted_at_ms,
            &Data {
                parent_id: Cow::Owned(None),
                groups: Cow::Borrowed(&call.groups),
                quote: Cow::Borrowed(&call.quote),
                limits: Cow::Borrowed(&call.limits),
                details: Cow::Borrowed(&call.details),
            },
        )?;
        row.call_id = Some(call.id.clone());
        row.provider = call.provider.clone();
        row.model = call.product.clone();
        Ok(Self {
            row,
            sets,
            claim: call.claim.as_deref(),
            limits: &call.limits,
        })
    }

    fn attempt(attempt: &'a Attempt) -> Result<Self> {
        let (mut row, sets) = blank(
            Side::Cost,
            &attempt.id,
            attempt.identity.as_ref(),
            &attempt.operation,
            attempt.dispatched_at_ms,
            &Data {
                parent_id: Cow::Borrowed(&attempt.parent_id),
                groups: Cow::Borrowed(&attempt.groups),
                quote: Cow::Borrowed(&attempt.quote),
                limits: Cow::Borrowed(&attempt.limits),
                details: Cow::Borrowed(&attempt.details),
            },
        )?;
        row.call_id = attempt.call_id.clone();
        row.purpose = Some(attempt.purpose.clone());
        row.provider = Some(attempt.provider.clone());
        row.credential_id = Some(attempt.credential_id.clone());
        row.account_id = attempt.account_id.clone();
        row.model = attempt.model.clone();
        Ok(Self {
            row,
            sets,
            claim: attempt.claim.as_deref(),
            limits: &attempt.limits,
        })
    }

    /// Returns false if it is already stored.
    async fn insert(&mut self, tx: &DatabaseTransaction) -> Result<bool> {
        if !insert_new(tx, self.row.clone()).await? {
            let stored = lock(tx, self.row.side, &self.row.id).await?;
            let same = stored.is_some_and(|stored| {
                stored.data == self.row.data
                    && stored.user_id == self.row.user_id
                    && stored.organization_id == self.row.organization_id
                    && stored.key_id == self.row.key_id
                    && stored.grant_id == self.row.grant_id
                    && stored.client_id == self.row.client_id
                    && stored.provider == self.row.provider
                    && stored.account_id == self.row.account_id
                    && stored.opened_at_ms == self.row.opened_at_ms
                    && stored.purpose == self.row.purpose
                    && stored.call_id == self.row.call_id
                    && stored.credential_id == self.row.credential_id
                    && stored.model == self.row.model
                    && stored.operation == self.row.operation
            });
            return if same {
                Ok(false)
            } else {
                Err(Error::Conflict)
            };
        }
        if self.sets.is_empty() {
            return Ok(true);
        }
        self.sets.sort_by(|a, b| {
            (a.set_id.as_str(), a.group_id.as_str()).cmp(&(&b.set_id, &b.group_id))
        });
        group_set::Entity::insert_many(self.sets.drain(..).map(IntoActiveModel::into_active_model))
            .on_conflict_do_nothing()
            .exec_without_returning(tx)
            .await
            .map_err(database)?;
        Ok(true)
    }
}

fn blank(
    side: Side,
    id: &str,
    identity: Option<&Identity>,
    operation: &str,
    opened_at_ms: i64,
    data: &Data<'_>,
) -> Result<(unit::Model, Vec<group_set::Model>)> {
    let mut sets = Vec::new();
    let mut set = |groups: &[String]| -> Result<Option<String>> {
        if groups.is_empty() {
            return Ok(None);
        }
        let mut groups: Vec<_> = groups.iter().collect();
        groups.sort();
        groups.dedup();
        let id = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&groups)?));
        sets.extend(groups.into_iter().map(|group| group_set::Model {
            set_id: id.clone(),
            group_id: group.clone(),
        }));
        Ok(Some(id))
    };
    let user_groups = set(&data.groups.users)?;
    let provider_groups = set(&data.groups.providers)?;
    let model_groups = set(&data.groups.models)?;
    let (grant_id, client_id) = match identity.map(|identity| &identity.access) {
        Some(Access::Grant { id, client_id, .. }) => (Some(id.clone()), Some(client_id.clone())),
        _ => (None, None),
    };
    let row = unit::Model {
        side,
        id: id.to_owned(),
        call_id: None,
        user_id: identity.map(|identity| identity.user_id.clone()),
        organization_id: identity.and_then(|identity| identity.organization_id.clone()),
        grant_id,
        client_id,
        key_id: identity.and_then(|identity| identity.key_id().map(str::to_owned)),
        provider: None,
        credential_id: None,
        account_id: None,
        model: None,
        operation: operation.to_owned(),
        purpose: None,
        price_rule: data
            .quote
            .as_ref()
            .as_ref()
            .map(|quote| quote.rule_id.clone()),
        user_groups,
        provider_groups,
        model_groups,
        opened_at_ms,
        data: serde_json::to_string(data)?,
        state: State::Open,
        outcome: None,
        note: None,
        finished_at_ms: None,
        touched_at_ms: opened_at_ms,
        currency: None,
        settled_nanos: 0,
        adjusted_nanos: 0,
        basis: None,
        measured: false,
        evidence_complete: false,
        evidence_version: None,
        revision: 0,
    };
    Ok((row, sets))
}

async fn lock(tx: &DatabaseTransaction, side: Side, id: &str) -> Result<Option<unit::Model>> {
    unit::Entity::find_by_id((side, id.to_owned()))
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
            settled_nanos: Set(row.settled_nanos),
            adjusted_nanos: Set(row.adjusted_nanos),
            basis: Set(row.basis),
            measured: Set(row.measured),
            evidence_complete: Set(row.evidence_complete),
            evidence_version: Set(row.evidence_version),
            revision: Set(row.revision),
            ..Default::default()
        })
        .filter(unit::Column::Side.eq(row.side))
        .filter(unit::Column::Id.eq(row.id.as_str()))
        .exec(tx)
        .await
        .map_err(database)?;
    Ok(())
}

/// The receipt of an entry posted before under the same ID.
async fn posted(
    tx: &DatabaseTransaction,
    unit: &unit::Model,
    observation_id: &str,
    data: &str,
) -> Result<Option<Receipt>> {
    let entry = entry::Entity::find()
        .filter(entry::Column::Side.eq(unit.side))
        .filter(entry::Column::UnitId.eq(unit.id.as_str()))
        .filter(entry::Column::ObservationId.eq(observation_id))
        .one(tx)
        .await
        .map_err(database)?;
    match entry {
        Some(entry) if entry.data != data => Err(Error::Conflict),
        entry => Ok(entry.map(|entry| Receipt {
            revision: entry.revision,
            effect: entry.effect,
            nanos: entry.nanos,
            duplicate: true,
            windows: Vec::new(),
        })),
    }
}

async fn quantities(tx: &DatabaseTransaction, unit: &unit::Model) -> Result<BTreeMap<Metric, i64>> {
    quantity::Entity::find()
        .filter(quantity::Column::Side.eq(unit.side))
        .filter(quantity::Column::UnitId.eq(unit.id.as_str()))
        .all(tx)
        .await
        .map_err(database)?
        .into_iter()
        .map(|row| Ok((metric(row.metric)?, row.quantity)))
        .collect()
}

pub(super) fn metric(name: String) -> Result<Metric> {
    Ok(serde_json::from_value(Value::String(name))?)
}

impl Store {
    /// Register work just before it is sent and reserve its strict limits, in
    /// one transaction. Pass both on first dispatch and only the new
    /// attempt for a retry. Any replay cancels the entire admission.
    /// Fails with [`Error::Conflict`] if an
    /// ID holds other work, or a quota was reset at the same moment.
    pub async fn admit<'a>(
        &self,
        call: Option<&'a Call>,
        attempt: Option<&'a Attempt>,
    ) -> Result<Admission<'a>> {
        if let (Some(call), Some(attempt)) = (call, attempt)
            && (attempt.call_id.as_deref() != Some(&call.id)
                || attempt.identity.as_ref() != Some(&call.identity))
        {
            return Err(Error::Conflict);
        }
        let openings = [
            call.map(Opening::call).transpose()?,
            attempt.map(Opening::attempt).transpose()?,
        ];
        let tx = self.begin().await?;
        let mut opened = Vec::new();
        for mut opening in openings.into_iter().flatten() {
            if !opening.insert(&tx).await? {
                tx.rollback().await.map_err(database)?;
                return Ok(Admission::Existing);
            }
            if let Some(key) = opening.claim {
                let owner = take_claim(&tx, opening.row.side, &opening.row.id, key).await?;
                if owner != opening.row.id {
                    tx.rollback().await.map_err(database)?;
                    return Ok(Admission::Claimed(owner));
                }
            }
            opened.push(opening);
        }
        if opened.is_empty() {
            return Ok(Admission::Existing);
        }
        let requests: Vec<_> = opened
            .iter()
            .flat_map(|opening| opening.limits.iter().map(|limit| (&opening.row, limit)))
            .collect();
        let refused = quota::reserve(&tx, &requests).await?;
        if !refused.is_empty() {
            tx.rollback().await.map_err(database)?;
            return Ok(Admission::Refused(refused));
        }
        tx.commit().await.map_err(database)?;
        Ok(Admission::Opened)
    }

    /// Record a call that was refused. It never counts as consumption. Returns
    /// false if the ID is taken.
    pub async fn reject(&self, call: &Call, reason: &str) -> Result<bool> {
        let mut opening = Opening::call(call)?;
        opening.row.state = State::Rejected;
        opening.row.note = Some(reason.to_owned());
        let tx = self.begin().await?;
        let inserted = opening.insert(&tx).await?;
        tx.commit().await.map_err(database)?;
        Ok(inserted)
    }

    /// Confirm that an attempt reached the upstream.
    pub async fn mark_sent(&self, attempt_id: &str, now_ms: i64) -> Result<bool> {
        let updated = unit::Entity::update_many()
            .col_expr(unit::Column::State, Expr::value(State::Sent))
            .col_expr(unit::Column::TouchedAtMs, Expr::value(now_ms))
            .filter(unit::Column::Side.eq(Side::Cost))
            .filter(unit::Column::Id.eq(attempt_id))
            .filter(unit::Column::State.eq(State::Open))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(updated.rows_affected == 1)
    }

    /// Give up on work whose result cannot be found out. Its reservations stay
    /// until a complete settlement.
    pub async fn mark_unknown(
        &self,
        side: Side,
        id: &str,
        note: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, side, id).await? else {
            return Ok(false);
        };
        if !matches!(unit.state, State::Open | State::Sent) {
            return Ok(false);
        }
        unit.revision += 1;
        quota::post(&tx, &unit, now_ms, Some(true), |share| (0, share.held)).await?;
        unit.state = State::Unknown;
        unit.note = Some(note.to_owned());
        unit.touched_at_ms = now_ms;
        update(&tx, &unit).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    /// Return the reservations of a unit that was certainly never sent. Returns
    /// false, changing nothing, once it was sent or settled.
    pub async fn release(&self, side: Side, id: &str, now_ms: i64) -> Result<bool> {
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, side, id).await? else {
            return Ok(false);
        };
        if unit.state != State::Open {
            return Ok(false);
        }
        unit.revision += 1;
        unit.state = State::Released;
        unit.touched_at_ms = now_ms;
        quota::post(&tx, &unit, now_ms, None, |_| (0, 0)).await?;
        update(&tx, &unit).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    /// Bind an external ID to a unit and return the unit that owns it, which is
    /// another one if it was bound before.
    pub async fn claim(&self, side: Side, id: &str, key: &str) -> Result<String> {
        take_claim(&self.db, side, id, key).await
    }

    pub async fn claimed(&self, side: Side, key: &str) -> Result<Option<String>> {
        let row = claim::Entity::find_by_id((side, key.to_owned()))
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.map(|row| row.unit_id))
    }

    /// Post one observation: its entry, the change of the unit, its quantities
    /// and windows, and the usage record it came from, in one transaction.
    /// Returns None if the unit was never admitted. An observation ID with
    /// different content fails with [`Error::Conflict`].
    pub async fn settle(
        &self,
        side: Side,
        id: &str,
        settlement: &Settlement,
        usage: Option<&UsageRecord>,
        now_ms: i64,
    ) -> Result<Option<Receipt>> {
        let data = serde_json::to_string(settlement)?;
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, side, id).await? else {
            return Ok(None);
        };
        if matches!(unit.state, State::Released | State::Rejected) {
            return Err(Error::Conflict);
        }
        if let Some(receipt) = posted(&tx, &unit, &settlement.observation_id, &data).await? {
            return Ok(Some(receipt));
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
        let new: BTreeMap<Metric, i64> = settlement
            .quantities
            .iter()
            .map(|(metric, count)| {
                Ok((
                    metric.clone(),
                    i64::try_from(*count).map_err(|_| Error::Conflict)?,
                ))
            })
            .collect::<Result<_>>()?;
        let old = match unit.evidence_version {
            Some(_) => quantities(&tx, &unit).await?,
            None => BTreeMap::new(),
        };
        // Amounts already posted cannot move to another currency.
        let foreign = (unit.settled_nanos != 0 || unit.adjusted_nanos != 0)
            && currency.is_some_and(|currency| unit.currency.as_ref() != Some(currency));
        let rank = (settlement.complete, settlement.version);
        let effect = match unit
            .evidence_version
            .map(|version| rank.cmp(&(unit.evidence_complete, version)))
        {
            Some(std::cmp::Ordering::Less) => Effect::Ignored,
            Some(std::cmp::Ordering::Equal)
                if !foreign
                    && old == new
                    && unit.settled_nanos == nanos
                    && unit.basis == basis
                    && unit.outcome == Some(settlement.outcome) =>
            {
                Effect::Ignored
            }
            Some(std::cmp::Ordering::Equal) => Effect::Disputed,
            _ if foreign => Effect::Disputed,
            _ => Effect::Applied,
        };

        unit.revision += 1;
        let mut delta = 0;
        let mut windows = Vec::new();
        match effect {
            Effect::Applied => {
                if let Some(usage) = usage {
                    if unit.side != Side::Cost
                        || usage.id != unit.id
                        || unit.user_id != usage.identity.user_id
                        || unit.organization_id != usage.identity.organization_id
                        || unit.key_id != usage.identity.key_id
                        || unit.grant_id != usage.identity.grant_id
                        || unit.provider.as_ref() != Some(&usage.provider)
                        || unit.credential_id.as_ref() != Some(&usage.credential_id)
                    {
                        return Err(Error::Conflict);
                    }
                    crate::usage::project(&tx, usage).await?;
                }
                delta = nanos
                    .checked_sub(unit.settled_nanos)
                    .ok_or(Error::Conflict)?;
                let old_currency = unit.currency.as_deref();
                let settled = unit.settled_nanos;
                let (changes, reserved) = quota::post(
                    &tx,
                    &unit,
                    now_ms,
                    Some(!settlement.complete || basis.is_none()),
                    |share| {
                        let (before, after) = match &share.measure {
                            Measure::Money(currency) => (
                                if old_currency == Some(currency.as_str()) {
                                    settled
                                } else {
                                    0
                                },
                                match &settlement.charge {
                                    Some(Charge::Free) => Some(0),
                                    Some(Charge::Amount {
                                        currency: unit,
                                        nanos,
                                        ..
                                    }) if unit == currency => Some(*nanos),
                                    _ => None,
                                },
                            ),
                            Measure::Quantity(metric) => (
                                old.get(metric).copied().unwrap_or(0),
                                Some(new.get(metric).copied().unwrap_or(0)),
                            ),
                        };
                        let keep = if settlement.complete && after.is_some() {
                            0
                        } else {
                            Ord::max(share.bound.saturating_sub(after.unwrap_or(0)), 0)
                        };
                        (after.unwrap_or(0).saturating_sub(before), keep)
                    },
                )
                .await?;
                windows = changes;
                unit.state = match (settlement.complete, reserved) {
                    (false, _) => State::Sent,
                    (true, false) => State::Settled,
                    (true, true) => State::Unknown,
                };
                unit.note = (unit.state == State::Unknown).then(|| "unknown amount".to_owned());
                unit.outcome = Some(settlement.outcome);
                unit.finished_at_ms = Some(settlement.finished_at_ms);
                if let Some(currency) = currency {
                    unit.currency = Some(currency.clone());
                }
                unit.settled_nanos = nanos;
                unit.basis = basis;
                unit.measured = !new.is_empty();
                (unit.evidence_complete, unit.evidence_version) = (rank.0, Some(rank.1));
                if old != new {
                    replace_quantities(&tx, &unit, !old.is_empty(), new).await?;
                }
            }
            Effect::Disputed => {
                (windows, _) =
                    quota::post(&tx, &unit, now_ms, Some(true), |share| (0, share.held)).await?;
                unit.state = State::Unknown;
                unit.note = Some("conflicting evidence".to_owned());
            }
            _ => {}
        }
        let entry = entry::Model {
            side,
            unit_id: unit.id.clone(),
            revision: unit.revision,
            observation_id: settlement.observation_id.clone(),
            effect,
            // An amount can also be withdrawn without a new one.
            currency: unit.currency.clone(),
            nanos: delta,
            basis,
            posted_at_ms: now_ms,
            data,
        };
        finish(tx, unit, entry, windows, now_ms).await.map(Some)
    }

    /// Post a manual correction in the currency of the unit. Returns None if
    /// the unit does not exist.
    pub async fn adjust(
        &self,
        side: Side,
        id: &str,
        adjustment: &Adjustment,
        now_ms: i64,
    ) -> Result<Option<Receipt>> {
        let data = serde_json::to_string(adjustment)?;
        let tx = self.begin().await?;
        let Some(mut unit) = lock(&tx, side, id).await? else {
            return Ok(None);
        };
        if matches!(unit.state, State::Released | State::Rejected) {
            return Err(Error::Conflict);
        }
        if let Some(receipt) = posted(&tx, &unit, &adjustment.id, &data).await? {
            return Ok(Some(receipt));
        }
        if *unit
            .currency
            .get_or_insert_with(|| adjustment.currency.clone())
            != adjustment.currency
        {
            return Err(Error::Conflict);
        }
        unit.revision += 1;
        unit.adjusted_nanos = unit
            .adjusted_nanos
            .checked_add(adjustment.nanos)
            .ok_or(Error::Conflict)?;
        let mut windows = Vec::new();
        if adjustment.affects_quota {
            (windows, _) = quota::post(&tx, &unit, now_ms, None, |share| {
                let money = matches!(&share.measure, Measure::Money(currency) if *currency == adjustment.currency);
                (if money { adjustment.nanos } else { 0 }, share.held)
            })
            .await?;
        }
        let entry = entry::Model {
            side,
            unit_id: unit.id.clone(),
            revision: unit.revision,
            observation_id: adjustment.id.clone(),
            effect: Effect::Adjusted,
            currency: Some(adjustment.currency.clone()),
            nanos: adjustment.nanos,
            basis: None,
            posted_at_ms: now_ms,
            data,
        };
        finish(tx, unit, entry, windows, now_ms).await.map(Some)
    }

    /// Show that long-running work is alive, so recovery leaves it alone.
    pub async fn touch(&self, side: Side, ids: &[&str], now_ms: i64) -> Result<()> {
        unit::Entity::update_many()
            .col_expr(unit::Column::TouchedAtMs, Expr::value(now_ms))
            .filter(unit::Column::Side.eq(side))
            .filter(unit::Column::Id.is_in(ids.iter().copied()))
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
            "UPDATE gpmux_ledger_units SET touched_at_ms = $1
             WHERE (side, id) IN (
                 SELECT side, id FROM gpmux_ledger_units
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

    /// Delete finished units last changed before `before_ms` with their entries
    /// and claims, and windows that ended by then. Units stay while they count
    /// towards a window that is still running. Never called by other retention.
    pub async fn prune_ledger(&self, before_ms: i64) -> Result<u64> {
        const BATCH: u64 = 1000;
        const UNITS: &str = "
DELETE FROM gpmux_ledger_units WHERE (side, id) IN (
    SELECT u.side, u.id FROM gpmux_ledger_units u
    WHERE u.touched_at_ms < $1 AND u.state IN ('settled', 'released', 'rejected')
      AND NOT EXISTS (
          SELECT 1 FROM gpmux_ledger_movements m JOIN gpmux_ledger_windows w ON w.id = m.window_id
          WHERE m.side = u.side AND m.unit_id = u.id AND NOT w.closed
            AND COALESCE(w.ends_at_ms, m.at_ms + w.length_ms, $1) >= $1)
    LIMIT $2)";
        const WINDOWS: &str = "
DELETE FROM gpmux_ledger_windows
WHERE (closed OR ends_at_ms < $1) AND NOT EXISTS (
    SELECT 1 FROM gpmux_ledger_movements m WHERE m.window_id = gpmux_ledger_windows.id)";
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

async fn take_claim(
    db: &impl ConnectionTrait,
    side: Side,
    unit_id: &str,
    key: &str,
) -> Result<String> {
    let row = claim::Model {
        side,
        key: key.to_owned(),
        unit_id: unit_id.to_owned(),
    };
    if insert_new(db, row).await? {
        return Ok(unit_id.to_owned());
    }
    let owner = claim::Entity::find_by_id((side, key.to_owned()))
        .one(db)
        .await
        .map_err(database)?;
    Ok(owner.ok_or(Error::Conflict)?.unit_id)
}

async fn replace_quantities(
    tx: &DatabaseTransaction,
    unit: &unit::Model,
    stored: bool,
    new: BTreeMap<Metric, i64>,
) -> Result<()> {
    if stored {
        quantity::Entity::delete_many()
            .filter(quantity::Column::Side.eq(unit.side))
            .filter(quantity::Column::UnitId.eq(unit.id.as_str()))
            .exec(tx)
            .await
            .map_err(database)?;
    }
    if new.is_empty() {
        return Ok(());
    }
    let rows = new
        .into_iter()
        .map(|(metric, quantity)| {
            Ok(quantity::Model {
                side: unit.side,
                unit_id: unit.id.clone(),
                metric: serde_json::from_value(serde_json::to_value(metric)?)?,
                quantity,
            }
            .into_active_model())
        })
        .collect::<Result<Vec<_>>>()?;
    quantity::Entity::insert_many(rows)
        .exec_without_returning(tx)
        .await
        .map_err(database)?;
    Ok(())
}

async fn finish(
    tx: DatabaseTransaction,
    mut unit: unit::Model,
    entry: entry::Model,
    windows: Vec<Change>,
    now_ms: i64,
) -> Result<Receipt> {
    unit.touched_at_ms = now_ms;
    update(&tx, &unit).await?;
    let receipt = Receipt {
        revision: entry.revision,
        effect: entry.effect,
        nanos: entry.nanos,
        duplicate: false,
        windows,
    };
    insert_new(&tx, entry).await?;
    tx.commit().await.map_err(database)?;
    Ok(receipt)
}
