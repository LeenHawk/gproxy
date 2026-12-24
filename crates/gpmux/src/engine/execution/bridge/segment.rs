//! One HTTP call. A response usually takes a single one.
use super::{super::history::Slot, Shared, failure::Failure};
use crate::{
    Call, Error, Reply, Route,
    convert::codec::{Event, collect, events},
    engine::{metering::Format, settlement, upstream},
    transport::{Body, Request, StreamError},
};
use bytes::Bytes;
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use http::Method;
use std::time::Duration;

/// An upstream that keeps its connection open after the last event must not
/// hold that event back for long.
const TAIL: Duration = Duration::from_secs(2);

pub(super) struct Segment {
    parts: BoxStream<'static, Part>,
    idle: Duration,
}

pub(super) enum Part {
    Event(Event),
    Refused(Failure),
    Failed(Error),
}

impl Segment {
    /// Nothing is sent before the first call of [`Segment::next`].
    pub fn new(shared: &Shared, model: Option<String>, body: Bytes, slot: Slot) -> Self {
        // Between two calls the connection can move to a new configuration.
        let session = shared.session();
        let route = Route {
            model,
            resources: Vec::new(),
            ..shared.route.clone()
        };
        let request = Request {
            method: Method::POST,
            path: "/v1/responses".into(),
            query: None,
            headers: shared.headers.clone(),
            body: Body::Complete(body),
        };
        let connection = (shared.local.clone(), slot);
        let config = &session.runtime.config;
        let (limit, idle) = (config.document_limit, config.stream_idle);
        let reply = settlement::dispatch(async move {
            let deadline = session.begin()?;
            let call = Call { route, request };
            session
                .http(call, deadline.into_std(), Some(connection))
                .await
        });
        let parts = stream::once(reply).flat_map(move |reply| parts(reply, limit));
        Self {
            parts: parts.boxed(),
            idle,
        }
    }

    pub async fn next(&mut self) -> Option<Part> {
        self.parts.next().await
    }

    /// Reading through HTTP EOF closes the meter and releases the leases.
    pub async fn drain(mut self) {
        let tail = async { while let Some(Part::Event(_)) = self.parts.next().await {} };
        let _ = tokio::time::timeout(self.idle.min(TAIL), tail).await;
    }
}

/// The gateway stops a stream with an error of its own.
fn broken(error: StreamError) -> Error {
    let error = match error {
        StreamError::Processing(error) => match error.downcast::<Error>() {
            Ok(error) => return *error,
            Err(error) => StreamError::Processing(error),
        },
        error => error,
    };
    Error::Upstream(crate::channel::Failure::Transport(error.to_string()))
}

fn parts(reply: Result<Reply, Error>, limit: usize) -> BoxStream<'static, Part> {
    let response = match reply {
        Ok(reply) => reply.response,
        Err(error) => return stream::once(async { Part::Failed(error) }).boxed(),
    };
    let (status, headers) = (response.status, response.headers);
    if status.is_success() && upstream::format(&headers) == Format::Sse {
        return events(response.body, limit)
            .map(|event| match event {
                Ok(event) => Part::Event(event),
                Err(error) => Part::Failed(broken(error)),
            })
            .boxed();
    }
    stream::once(async move {
        match collect(response.body, limit).await {
            Ok(body) if status.is_success() => {
                let mut data = b"{\"type\":\"response.completed\",\"response\":".to_vec();
                data.extend_from_slice(&body);
                data.push(b'}');
                Part::Event(Event {
                    name: Some("response.completed".into()),
                    data: data.into(),
                })
            }
            Ok(body) => Part::Refused(Failure::refused(status, &headers, &body)),
            Err(_) if status.is_success() => {
                Part::Refused(Failure::new(502, "server_error", "upstream request failed"))
            }
            Err(_) => Part::Refused(Failure::refused(status, &headers, &[])),
        }
    })
    .boxed()
}
