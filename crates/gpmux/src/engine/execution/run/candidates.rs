//! Each child owns its dispatch and permit until its decoder finishes.
//! Jobs are polled by the caller's response stream, with no detached sends.
use super::{
    Access, Choice, DispatchScope, Error, Instant, Pending, Request, Route, Session, Steps,
    Verified, copy_request, evidence, exchange,
};
use crate::{
    convert::generation::{CandidateJob, CandidateResponse},
    engine::{accounting::CostEvidence, routing::Flight},
    transport::StreamError,
};
use std::sync::Arc;

struct Batch {
    session: Session,
    verified: Verified,
    route: Route,
    streaming: bool,
    choice: Choice,
    caller: crate::rewrite::CallerHeaders,
    id: String,
    started: i64,
    deadline: Instant,
}

pub(super) fn jobs(
    steps: &Steps<'_, '_>,
    request: Request,
    first: Pending,
    count: u32,
    deadline: Instant,
    flight: Flight,
) -> impl Iterator<Item = CandidateJob> + Send + 'static + use<> {
    let batch = Arc::new(Batch {
        session: steps.run.session.clone(),
        verified: steps.run.verified.clone(),
        route: steps.run.route.clone(),
        streaming: steps.run.streaming,
        choice: steps.choice.clone(),
        caller: steps.state.caller().clone(),
        id: steps.run.id.clone(),
        started: steps.run.started,
        deadline,
    });
    let siblings = flight.siblings();
    let mut first = Some((first, flight));
    let base = *steps.ordinal;
    let logical = steps.logical.child(base);
    (0..count).map(move |index| -> CandidateJob {
        let batch = batch.clone();
        let initial = first.take();
        let send = initial
            .is_none()
            .then(|| copy_request(&request).expect("buffered candidate"));
        // The first admission advanced the parent's ordinal. Each subsequent
        // child advances its own copy once, independently of completion order.
        let mut ordinal = if index == 0 { base } else { base + index - 1 };
        let mut logical = logical.child(ordinal);
        let sibling = siblings.clone();
        Box::pin(async move {
            let result = async {
                let rt = &batch.session.runtime;
                if index != 0 && batch.session.entrance.verify(&rt.store).await? != batch.verified {
                    return Err(Error::Forbidden);
                }
                let caller = rt
                    .accounting
                    .caller(&batch.verified.caller, batch.verified.grant.as_ref())
                    .map_err(Error::Accounting)?;
                let access = Access::new(
                    &caller,
                    batch.route.operation.kind().as_str(),
                    batch.route.model.as_deref(),
                )
                .map_err(|_| Error::Forbidden)?;
                let scope = DispatchScope {
                    session: &batch.session,
                    verified: &batch.verified,
                    route: &batch.route,
                    access: &access,
                    rules: access.rules(),
                    streaming: batch.streaming,
                    id: batch.id.clone(),
                    started: batch.started,
                    capture: None,
                };
                scope.current()?;
                let supply = rt
                    .store
                    .supply(&[batch.choice.target.credential_id.as_str()])
                    .await
                    .map_err(|_| Error::Unavailable)?;
                let mut steps = Steps {
                    run: &scope,
                    choice: &batch.choice,
                    supply: &supply,
                    ordinal: &mut ordinal,
                    logical: &mut logical,
                    state: crate::rewrite::Attempt::new(batch.caller.clone()),
                    replay: None,
                    vault: None,
                    history: None,
                };
                let (pending, flight) = match initial {
                    Some(first) => first,
                    None => {
                        let pending = steps
                            .admit(
                                "candidate",
                                batch.choice.target.operation,
                                send.expect("sibling request"),
                            )
                            .await?;
                        (pending, sibling())
                    }
                };
                let start = Instant::now();
                let mut sent = steps.receive(pending, false).await?;
                if let Some(refusal) = sent.refusal.filter(|r| r.renewable.is_some()) {
                    rt.refused(&sent.target, sent.at, refusal, &supply).await;
                }
                exchange::track(&mut sent.reply, flight, start);
                Ok::<_, Error>(sent)
            };
            let sent = tokio::time::timeout_at(batch.deadline.into(), result)
                .await
                .map_err(|_| StreamError::Upstream("candidate deadline exceeded".into()))?
                .map_err(processing)?;
            let mut response = sent.reply;
            let physical = sent.physical;
            let status = response.status;
            if !status.is_success() {
                exchange::collect(&mut response, batch.session.runtime.config.document_limit)
                    .await
                    .map_err(processing)?;
                physical.fail(evidence(status)).await.map_err(processing)?;
                return Ok(CandidateResponse {
                    response,
                    settle: Box::pin(async { Ok(()) }),
                });
            }
            let settle = Box::pin(async move {
                physical
                    .complete(CostEvidence::Metered)
                    .await
                    .map_err(processing)
            });
            Ok(CandidateResponse { response, settle })
        })
    })
}

fn processing(error: Error) -> StreamError {
    StreamError::Processing(Box::new(error))
}
