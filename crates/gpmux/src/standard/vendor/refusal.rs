//! Read an error answer to learn what it says about the credential. The caller
//! still receives the complete answer.
use super::supply::now_ms;
use crate::{
    channel::{
        Failure, Reason, Target,
        builtin::{Account, Provider},
    },
    transport::{Body, Response},
};
use bytes::BytesMut;
use futures_util::{StreamExt, stream};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

const LIMIT: usize = 256 * 1024;
const WAIT: Duration = Duration::from_secs(5);

/// An answer that is too long or too slow is left to its status.
pub(super) async fn check(
    provider: &Provider,
    account: &Account,
    target: &Target,
    mut response: Response,
) -> Result<Response, Failure> {
    if !response.status.is_client_error() {
        return Ok(response);
    }
    response.body = read(response.body).await;
    let Body::Complete(body) = &response.body else {
        return Ok(response);
    };
    let refusal = provider.refusal(target, response.status, &response.headers, body, now_ms());
    let Some(mut refusal) = refusal else {
        return Ok(response);
    };
    if refusal.reason == Reason::Unauthorized && provider.renewable(account) {
        refusal.renewable = Some(account.version);
    }
    let Body::Complete(body) = response.body else {
        unreachable!("read above")
    };
    Err(Failure::Refused(
        refusal,
        Box::new(Response {
            status: response.status,
            headers: response.headers,
            body: body.into(),
        }),
    ))
}

async fn read(body: Body) -> Body {
    let mut rest = match body {
        Body::Stream(stream) => stream,
        complete => return complete,
    };
    let until = Instant::now() + WAIT;
    let mut read = BytesMut::new();
    let mut error = None;
    while read.len() <= LIMIT {
        match timeout_at(until, rest.next()).await {
            Ok(Some(Ok(chunk))) => read.extend_from_slice(&chunk),
            Ok(None) => return Body::Complete(read.freeze()),
            Ok(Some(Err(e))) => {
                error = Some(Err(e));
                rest = Box::pin(stream::empty());
                break;
            }
            Err(_) => break,
        }
    }
    let head = stream::iter([Ok(read.freeze())].into_iter().chain(error));
    Body::Stream(Box::pin(head.chain(rest)))
}
