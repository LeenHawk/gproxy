//! A vendor operation may perform several HTTP calls. Keep evidence on the
//! enclosing attempt so the normalized reply is never billed a second time.
use super::{Metering, capture::now_ms, metering::Format, upstream};
use crate::{
    client::{ClientFuture, OutboundClient},
    protocol::{
        HttpOperation, Operation,
        operation::{claude, gemini, openai},
    },
    store::VendorExchange,
    transport::{Body, Request, Response},
};
use futures_util::stream::poll_fn;
use std::{
    sync::{Arc, Mutex},
    task::Poll,
};

#[derive(Clone, Default)]
pub(super) struct Exchanges(Arc<Mutex<Vec<VendorExchange>>>);

impl Exchanges {
    fn rows(&self) -> std::sync::MutexGuard<'_, Vec<VendorExchange>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn take(&self) -> Vec<VendorExchange> {
        std::mem::take(&mut *self.rows())
    }
}

#[derive(Clone)]
struct Scope {
    exchanges: Exchanges,
    response_limit: usize,
    event_limit: usize,
}

tokio::task_local! { static CURRENT: Scope; }

/// Bind the pooled client to this dispatch only while polling its future
/// or the returned body. A streaming channel may fetch more pages on demand.
pub(super) async fn send(
    exchanges: Exchanges,
    response_limit: usize,
    event_limit: usize,
    future: super::execution::endpoint::SendRequest,
) -> Result<Response, crate::channel::Failure> {
    let scope = Scope {
        exchanges,
        response_limit,
        event_limit,
    };
    let mut response = CURRENT.scope(scope.clone(), future).await?;
    if let Body::Stream(mut stream) = response.body {
        response.body = Body::Stream(Box::pin(poll_fn(move |cx| {
            CURRENT.sync_scope(scope.clone(), || stream.as_mut().poll_next(cx))
        })));
    }
    Ok(response)
}

pub(crate) struct Client(pub Arc<dyn OutboundClient>);

// Vendor endpoints can mix protocol calls with account, catalog or upload
// calls. Do not feed unrelated JSON through the generation meter.
fn operation(path: &str) -> Option<Operation> {
    if path.ends_with("/chat/completions") {
        Some(openai::ChatCompletion::OPERATION)
    } else if path.ends_with("/responses") {
        Some(openai::Responses::OPERATION)
    } else if path.ends_with("/messages") {
        Some(claude::Messages::OPERATION)
    } else if path.ends_with(":generateContent") || path.ends_with(":streamGenerateContent") {
        Some(gemini::GenerateContent::OPERATION)
    } else {
        None
    }
}

struct Transfer {
    rows: Exchanges,
    index: usize,
    bytes: u64,
    complete: bool,
}

impl Transfer {
    fn update(&self, edit: impl FnOnce(&mut VendorExchange)) {
        if let Some(row) = self.rows.rows().get_mut(self.index) {
            edit(row)
        }
    }

    fn observe(mut self, body: &mut Body) {
        match body {
            Body::Complete(data) => {
                self.bytes = data.len() as u64;
                self.complete = true;
            }
            Body::Stream(input) => {
                let mut stream = std::mem::replace(input, Box::pin(futures_util::stream::empty()));
                let mut transfer = Some(self);
                *input = Box::pin(poll_fn(move |cx| {
                    let item = stream.as_mut().poll_next(cx);
                    if let Some(t) = &mut transfer {
                        match &item {
                            Poll::Ready(Some(Ok(b))) => t.bytes += b.len() as u64,
                            Poll::Ready(end) => {
                                t.complete = end.is_none();
                                transfer.take();
                            }
                            Poll::Pending => {}
                        }
                    }
                    item
                }));
            }
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.update(|row| {
            row.complete = self.complete;
            row.response_bytes = self.bytes;
            row.ended_at_ms = Some(now_ms());
        });
    }
}

impl OutboundClient for Client {
    fn send<'a>(&'a self, endpoint: &'a str, request: Request) -> ClientFuture<'a, Response> {
        let Ok(scope) = CURRENT.try_with(Clone::clone) else {
            return self.0.send(endpoint, request);
        };
        Box::pin(async move {
            let op = operation(&request.path);
            let rows = scope.exchanges;
            let index = {
                let mut entries = rows.rows();
                let index = entries.len();
                entries.push(VendorExchange {
                    method: request.method.to_string(),
                    dialect: op.map(|op| op.dialect().as_str().to_owned()),
                    started_at_ms: now_ms(),
                    ..Default::default()
                });
                index
            };
            let transfer = Transfer {
                rows: rows.clone(),
                index,
                bytes: 0,
                complete: false,
            };
            let mut response = self.0.send(endpoint, request).await?;
            transfer.update(|r| {
                r.status = Some(response.status.as_u16());
                r.headers_at_ms = Some(now_ms());
            });
            if let Some(operation) = op
                && response.status.is_success()
            {
                crate::standard::detect_events(operation, &mut response).await;
                let format = upstream::format(&response.headers);
                let limit = if format == Format::Sse {
                    scope.event_limit
                } else {
                    scope.response_limit
                };
                if let Some(tap) = Metering::new(limit, move |usage| {
                    if let Some(row) = rows.rows().get_mut(index) {
                        row.quantities = usage.quantities;
                        row.completeness = Some(usage.completeness);
                    }
                })
                .start(operation)
                {
                    tap.response(&mut response.body, format, None);
                }
            }
            transfer.observe(&mut response.body);
            Ok(response)
        })
    }
}
