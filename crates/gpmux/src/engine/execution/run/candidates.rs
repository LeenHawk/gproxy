//! Sequential single-candidate calls on the already selected target.
//! Polling this stream finishes the previous dispatch, releasing its permit
//! before the next admission. Dropping it cancels any outstanding work.
use super::{
    Access, Choice, DispatchScope, Error, Instant, Logical, Physical, Request, Response, Route,
    Session, Steps, Verified, copy_request, evidence,
};
use crate::{
    channel::Failure,
    transport::{Incoming, StreamError},
};
use futures_util::stream;

pub(super) struct Series {
    session: Session,
    verified: Verified,
    route: Route,
    streaming: bool,
    choice: Choice,
    id: String,
    started: i64,
    deadline: Instant,
    logical: Logical,
    ordinal: u32,
    request: Request,
    remaining: u32,
    current: Physical,
}

impl Series {
    pub(super) fn new(
        steps: &Steps<'_, '_>,
        request: Request,
        remaining: u32,
        current: Physical,
        deadline: Instant,
    ) -> Self {
        Self {
            session: steps.run.session.clone(),
            verified: steps.run.verified.clone(),
            route: steps.run.route.clone(),
            streaming: steps.run.streaming,
            choice: steps.choice.clone(),
            id: steps.run.id.clone(),
            started: steps.run.started,
            deadline,
            logical: steps.logical.children(),
            ordinal: *steps.ordinal,
            request,
            remaining,
            current,
        }
    }

    pub(super) fn responses(self) -> Incoming<Response> {
        Box::pin(stream::try_unfold(self, |mut series| async move {
            series.current.candidate().await.map_err(processing)?;
            if series.remaining == 0 {
                return Ok(None);
            }
            let deadline = series.deadline;
            let request =
                copy_request(&series.request).ok_or_else(|| processing(Error::Unavailable))?;
            let result = async {
                let rt = &series.session.runtime;
                if series.session.entrance.verify(&rt.store).await? != series.verified {
                    return Err(Error::Forbidden);
                }
                let caller = rt
                    .accounting
                    .caller(&series.verified.caller, series.verified.grant.as_ref())
                    .map_err(Error::Accounting)?;
                let access = Access::new(
                    &caller,
                    series.route.operation.kind().as_str(),
                    series.route.model.as_deref(),
                )
                .map_err(|_| Error::Forbidden)?;
                let scope = DispatchScope {
                    session: &series.session,
                    verified: &series.verified,
                    route: &series.route,
                    access: &access,
                    rules: access.rules(),
                    streaming: series.streaming,
                    id: series.id.clone(),
                    started: series.started,
                    capture: None,
                };
                scope.current()?;
                let supply = rt
                    .store
                    .supply(&[series.choice.target.credential_id.as_str()])
                    .await
                    .map_err(|_| Error::Unavailable)?;
                let mut steps = Steps {
                    run: &scope,
                    choice: &series.choice,
                    supply: &supply,
                    ordinal: &mut series.ordinal,
                    logical: &mut series.logical,
                    state: Default::default(),
                    replay: None,
                };
                let sent = steps
                    .dispatch("candidate", series.choice.target.operation, request, false)
                    .await?;
                let status = sent.reply.status;
                if !status.is_success() {
                    drop(sent.reply);
                    sent.physical.fail(evidence(status)).await?;
                    return Err(Error::Upstream(Failure::Rejected(status)));
                }
                Ok(sent)
            };
            let sent = tokio::time::timeout_at(deadline.into(), result)
                .await
                .map_err(|_| StreamError::Upstream("candidate deadline exceeded".into()))?
                .map_err(processing)?;
            series.current = sent.physical;
            series.remaining -= 1;
            Ok(Some((sent.reply, series)))
        }))
    }
}
fn processing(error: Error) -> StreamError {
    StreamError::Processing(Box::new(error))
}
