//! A poll reports the result of work admitted by a previous request. Bind
//! the job to that work and charge its cumulative evidence once at the price
//! in force then, irrespective of how often it is retrieved.
use crate::{
    engine::accounting::{Accounting, CostEvidence, Error, Observation},
    metering::{Completeness, Metric, Usage},
    store::{
        Store, UsageRecord,
        ledger::{Attempt, Outcome, State},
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
    let owner = store.claim(&attempt.id, &key(attempt, id)).await?;
    if owner != attempt.id {
        return Err(crate::store::Error::Conflict.into());
    }
    Ok(())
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
    let Some(owner) = store.claimed(&key(attempt, &job)).await? else {
        return Err(Error::Missing);
    };
    let unit = store.ledger_unit(&owner).await?.ok_or(Error::Missing)?;
    if unit.identity != attempt.identity || unit.credential_id != attempt.credential_id {
        return Err(Error::Forbidden);
    }
    if unit.state == State::Settled {
        return Ok(());
    }
    let original = unit.into_attempt();
    let final_record = UsageRecord {
        exchanges: Vec::new(),
        id: owner.clone(),
        upstream_id: owner,
        downstream_ids: original.call_id.iter().cloned().collect(),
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
    let observation = Observation {
        record: &final_record,
        version: 2,
        outcome: Outcome::Succeeded,
        cost: CostEvidence::Metered,
    };
    accounting.settle(store, &original, observation, now).await
}
