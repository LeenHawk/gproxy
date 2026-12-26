//! A poll reports the result of work admitted by a previous request. Bind
//! the job to that work and charge its cumulative evidence once at the price
//! in force then, irrespective of how often it is retrieved.
use super::unit::{bare, charge};
use crate::{
    billing::pricing::{Charge, Cost, Evidence, Money, Share, Status},
    engine::accounting::{Accounting, CostEvidence, Error, Observation, UpstreamObservation},
    metering::{Completeness, Metric, Usage},
    store::{
        Store, UsageRecord,
        ledger::{Attempt, LedgerAccess, Outcome, Side, State, Unit},
    },
};

fn key(attempt: &Attempt, job: &str) -> String {
    serde_json::to_string(&(
        "video",
        &attempt.provider,
        attempt
            .account_id
            .as_ref()
            .unwrap_or(&attempt.credential_id),
        job,
    ))
    .expect("string IDs")
}

pub(super) fn queued(operation: &str, usage: &Usage) -> bool {
    operation == "create_video"
        && usage.video_job_id.is_some()
        && !usage.quantities.contains_key(&Metric::Videos)
}

/// The job is claimed before any caller can poll it.
pub(crate) async fn bind(store: &Store, attempt: &Attempt, id: &str) -> Result<(), Error> {
    let owner = store
        .claim(Side::Cost, &attempt.id, &key(attempt, id))
        .await?;
    if owner != attempt.id {
        return Err(crate::store::Error::Conflict.into());
    }
    Ok(())
}

fn settled(cost: &Unit) -> Charge {
    match &cost.currency {
        Some(currency) if cost.basis.is_some() => Charge::confirmed(
            Money {
                currency: currency.clone(),
                nanos: cost.settled_nanos,
            },
            None,
        ),
        _ => bare(Status::Free),
    }
}

pub(super) async fn poll(
    store: &Store,
    accounting: &Accounting,
    attempt: &Attempt,
    record: &mut UsageRecord,
    now: i64,
) -> Result<(), Error> {
    let Some(job) = record.usage.video_job_id.clone() else {
        return Ok(());
    };
    let finished = record.usage.quantities.contains_key(&Metric::Videos);
    let mut result = super::unit::unmeasured(Completeness::Complete);
    std::mem::swap(&mut record.usage, &mut result);
    if !finished {
        return Ok(());
    }
    let Some(owner) = store.claimed(Side::Cost, &key(attempt, &job)).await? else {
        return Err(Error::Missing);
    };
    let cost = store
        .ledger_unit(LedgerAccess::Operator, Side::Cost, &owner)
        .await?
        .ok_or(Error::Missing)?
        .unit;
    if cost.identity != attempt.identity
        || cost.credential_id != Some(attempt.credential_id.clone())
    {
        return Err(Error::Forbidden);
    }
    let Some(id) = cost.call_id.as_ref() else {
        return Err(Error::Missing);
    };
    let sale = store
        .ledger_unit(LedgerAccess::Operator, Side::Sale, id)
        .await?
        .ok_or(Error::Missing)?
        .unit;
    if cost.state == State::Settled && sale.state == State::Settled {
        return Ok(());
    }
    // An amount already posted stays, even if the price has changed since.
    let posted = (cost.state == State::Settled).then(|| settled(&cost));
    let sold = sale.state == State::Settled;
    let mut original = cost.into_attempt()?;
    let mut call = sale.into_call()?;
    if posted.is_none() {
        accounting
            .requote_attempt(store, &mut original, now)
            .await?;
    }
    let final_record = UsageRecord {
        exchanges: Vec::new(),
        id: owner.clone(),
        upstream_id: owner,
        downstream_ids: vec![call.id.clone()],
        identity: record.identity.clone(),
        provider: original.provider.clone(),
        credential_id: original.credential_id.clone(),
        operation: original.operation.clone(),
        model: original.model.clone(),
        attempt: None,
        started_at_ms: original.dispatched_at_ms,
        ended_at_ms: now,
        timing: Default::default(),
        unit: None,
        usage: result,
    };
    let evidence = UpstreamObservation {
        record: &final_record,
        version: 2,
        outcome: Outcome::Succeeded,
        observation_id: &attempt.id,
        cost: CostEvidence::Metered,
    };
    let price = match posted {
        Some(price) => price,
        None => {
            accounting
                .settle_attempt(store, &original, evidence, now)
                .await?;
            charge(
                accounting,
                original.quote.as_ref(),
                &final_record.usage,
                &CostEvidence::Metered,
            )
        }
    };
    if sold {
        return Ok(());
    }
    accounting.requote_call(store, &mut call, now).await?;
    let costs = [Cost {
        unit: &original.id,
        kind: &original.purpose,
        charge: &price,
        share: Share::WHOLE,
    }];
    accounting
        .settle_call(
            store,
            &call,
            Observation {
                id: &attempt.id,
                version: 2,
                outcome: Outcome::Succeeded,
                finished_at_ms: now,
                evidence: Evidence {
                    costs: &costs,
                    ..Evidence::new(&final_record.usage)
                },
            },
            now,
        )
        .await?;
    Ok(())
}
