//! The boundary where a response is handed to the caller.
use super::{Logical, Physical, join, unit::End};
use crate::{
    Error,
    engine::{accounting::CostEvidence, capture::now_ms},
    store::ledger::Outcome,
    transport::{Body, ByteStream, Response, StreamError},
};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use http::{StatusCode, header::CONTENT_LENGTH};
use std::{mem::replace, time::Duration};
use tokio::time::timeout;

pub(super) async fn deliver(
    physical: Option<Physical>,
    logical: Logical,
    mut response: Response,
    idle: Duration,
) -> Result<Response, Error> {
    let left = response
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse().ok());
    // The server never reads a body it may not send.
    let bodiless = left == Some(0)
        || matches!(
            response.status,
            StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
        );
    let mut delivery = Delivery {
        body: None,
        units: Some((physical, logical)),
        status: response.status,
        headers_at_ms: now_ms(),
        idle,
        left,
        last: None,
        delivered: false,
    };
    match replace(&mut response.body, Body::Complete(Bytes::new())) {
        Body::Stream(body) if !bodiless => {
            delivery.body = Some(body);
            response.body = Body::Stream(Box::pin(stream::unfold(
                delivery,
                |mut delivery| async move {
                    let item = delivery.next().await?;
                    Some((item, delivery))
                },
            )));
        }
        Body::Stream(body) => {
            drop(body);
            delivery.settle(Outcome::Succeeded).await?;
        }
        body => {
            response.body = body;
            delivery.settle(Outcome::Succeeded).await?;
        }
    }
    Ok(response)
}

struct Delivery {
    body: Option<ByteStream>,
    units: Option<(Option<Physical>, Logical)>,
    status: StatusCode,
    headers_at_ms: i64,
    idle: Duration,
    /// Bytes still expected. A server stops reading at the declared length, so
    /// the last chunk is held back until the end is seen and settled.
    left: Option<u64>,
    last: Option<Bytes>,
    delivered: bool,
}

impl Delivery {
    async fn next(&mut self) -> Option<Result<Bytes, StreamError>> {
        loop {
            let Some(body) = &mut self.body else {
                return self.last.take().map(Ok);
            };
            let error = match timeout(self.idle, body.next()).await {
                Ok(Some(Ok(chunk))) if chunk.is_empty() => continue,
                Ok(Some(Ok(chunk))) => {
                    if let Some(left) = &mut self.left {
                        *left = left.saturating_sub(chunk.len() as u64);
                        if *left == 0 {
                            self.last = Some(chunk);
                            continue;
                        }
                    }
                    self.delivered = true;
                    return Some(Ok(chunk));
                }
                Ok(None) => match self.settle(Outcome::Succeeded).await {
                    Ok(()) => continue,
                    Err(error) => StreamError::Processing(Box::new(error)),
                },
                // The original error is reported. The task logs its own.
                Ok(Some(Err(error))) => {
                    let _ = self
                        .settle(match error {
                            StreamError::Client(_) | StreamError::Cancelled => Outcome::Cancelled,
                            _ => Outcome::Failed,
                        })
                        .await;
                    error
                }
                Err(_) => {
                    let _ = self.settle(Outcome::Failed).await;
                    StreamError::Upstream("response deadline exceeded".into())
                }
            };
            self.last = None;
            return Some(Err(error));
        }
    }

    async fn settle(&mut self, outcome: Outcome) -> Result<(), Error> {
        let (cost, sale) = self.end(outcome);
        let cost = match cost {
            Some(task) => join(task).await.map(drop),
            None => Ok(()),
        };
        let sale = match sale {
            Some(task) => join(task).await,
            None => Ok(()),
        };
        // A failed posting must not turn a delivered response into a
        // replayable request. Both units have durable recovery identities.
        if let Err(error) = cost.and(sale) {
            tracing::error!(%error,"delivery needs reconciliation");
        }
        Ok(())
    }

    /// Both tasks learn the result before anything is awaited.
    fn end(&mut self, outcome: Outcome) -> (Option<Cost>, Option<Sale>) {
        // Dropping the body publishes what was measured so far.
        self.body = None;
        let Some((physical, logical)) = self.units.take() else {
            return (None, None);
        };
        // The translated stream reports pre-terminal failures as StreamError.
        // A reset after its terminal event cannot undo completed delivery.
        // A refusal can reach a streaming client inside a successful response.
        let refused = physical.as_ref().is_some_and(|physical| physical.refused);
        let outcome = if refused || self.status.is_client_error() || self.status.is_server_error() {
            Outcome::Failed
        } else if outcome != Outcome::Succeeded && self.delivered {
            Outcome::Partial
        } else {
            outcome
        };
        let cost = physical.map(|physical| {
            let evidence = if physical.refused {
                CostEvidence::Unconsumed
            } else {
                CostEvidence::Metered
            };
            physical.end(End {
                headers_at_ms: Some(self.headers_at_ms),
                deliver: true,
                ..End::new(outcome, evidence)
            })
        });
        (cost, logical.end(outcome))
    }
}

type Cost = tokio::task::JoinHandle<Result<crate::metering::Usage, Error>>;
type Sale = tokio::task::JoinHandle<Result<(), Error>>;

impl Drop for Delivery {
    fn drop(&mut self) {
        self.end(Outcome::Cancelled);
    }
}
