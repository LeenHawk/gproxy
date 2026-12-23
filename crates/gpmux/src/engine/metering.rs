//! Observe the channel's standard protocol. No background reader, queue or second poll.
use crate::{
    metering::{Meter, Multipart, Part, RequestFacts, Sse, Usage},
    protocol::Operation,
    transport::Body,
};
use futures_util::stream::poll_fn;
use std::{
    sync::{Arc, OnceLock},
    task::Poll,
};

/// The limit bounds a streamed JSON document or one SSE event, never the forwarded body.
/// The callback runs inline (possibly on drop) and should only hand off the result.
pub struct Metering {
    limit: usize,
    publish: Box<dyn FnOnce(Usage) + Send>,
}

impl Metering {
    pub fn new(limit: usize, publish: impl FnOnce(Usage) + Send + 'static) -> Self {
        Self {
            limit,
            publish: Box::new(publish),
        }
    }

    pub(super) fn start(self, operation: Operation) -> Option<Tap> {
        Some(Tap {
            meter: Meter::new(operation)?,
            config: self,
            request: None,
        })
    }
}

pub(super) struct Tap {
    pub meter: Meter,
    config: Metering,
    request: Option<Arc<OnceLock<RequestFacts>>>,
}

impl Tap {
    /// A channel can reject an exchange before admission. Only admitted
    /// exchanges receive a settlement callback.
    pub(super) fn attach(&mut self, metering: Metering) {
        self.config = metering;
    }

    fn publish(mut self) {
        if let Some(request) = self.request
            && let Some(facts) = request.get()
        {
            self.meter.request(facts.clone());
        }
        (self.config.publish)(self.meter.finish());
    }

    pub fn request(&mut self, body: &mut Body, mut form: Option<Multipart>) {
        if self.meter.operation().kind() == crate::protocol::OperationKind::RetrieveVideo {
            return;
        }
        let stream = match body {
            Body::Complete(bytes) => {
                if let Some(mut form) = form {
                    form.push(bytes);
                    self.meter.request(form.finish());
                } else {
                    self.meter.bytes(Part::Request, bytes);
                }
                return;
            }
            Body::Stream(stream) => stream,
        };
        let facts = Arc::new(OnceLock::new());
        self.request = Some(facts.clone());
        let mut buffer = JsonBuffer::new(self.config.limit);
        let operation = self.meter.operation();
        let mut input = std::mem::replace(stream, Box::pin(futures_util::stream::empty()));
        *stream = Box::pin(poll_fn(move |cx| {
            let next = input.as_mut().poll_next(cx);
            match &next {
                Poll::Ready(Some(Ok(bytes))) => match &mut form {
                    Some(form) => form.push(bytes),
                    None => buffer.push(bytes),
                },
                Poll::Ready(None) => {
                    let value = match form.take() {
                        Some(form) => Some(form.finish()),
                        None => buffer
                            .take()
                            .and_then(|b| RequestFacts::from_bytes(operation, &b).ok()),
                    };
                    if let Some(value) = value {
                        let _ = facts.set(value);
                    }
                }
                _ => {}
            }
            next
        }));
    }

    pub fn response(mut self, body: &mut Body, format: Format, parsed: Option<&serde_json::Value>) {
        if let Some(value) = parsed {
            self.meter.json(Part::Response, value);
            return self.publish();
        }
        let limit = self.config.limit;
        let reader = match format {
            Format::Json => Reader::Json(JsonBuffer::new(limit)),
            Format::Sse => Reader::Events(Sse::new(limit)),
            Format::Other => return self.publish(),
        };
        let stream = match body {
            Body::Stream(stream) => stream,
            Body::Complete(bytes) => {
                match reader {
                    Reader::Events(mut sse) => {
                        sse.push(&mut self.meter, bytes);
                        sse.finish(&mut self.meter);
                    }
                    Reader::Json(_) => self.meter.bytes(Part::Response, bytes),
                }
                return self.publish();
            }
        };
        let mut input = std::mem::replace(stream, Box::pin(futures_util::stream::empty()));
        let mut watch = Watch(Some((self, reader)));
        *stream = Box::pin(poll_fn(move |cx| {
            let next = input.as_mut().poll_next(cx);
            match &next {
                Poll::Ready(Some(Ok(bytes))) => watch.push(bytes),
                Poll::Ready(Some(Err(_))) => watch.end(true),
                Poll::Ready(None) => watch.end(false),
                Poll::Pending => {}
            }
            next
        }));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Json,
    Sse,
    Other,
}

struct JsonBuffer {
    bytes: Option<Vec<u8>>,
    limit: usize,
}

impl JsonBuffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Some(Vec::new()),
            limit,
        }
    }
    fn push(&mut self, data: &[u8]) {
        if let Some(bytes) = &mut self.bytes {
            if data.len() <= self.limit - bytes.len() {
                bytes.extend_from_slice(data);
            } else {
                self.bytes = None;
            }
        }
    }
    fn take(&mut self) -> Option<Vec<u8>> {
        self.bytes.take()
    }
}

enum Reader {
    Events(Sse),
    Json(JsonBuffer),
}

struct Watch(Option<(Tap, Reader)>);

impl Watch {
    fn push(&mut self, bytes: &[u8]) {
        if let Some((tap, reader)) = &mut self.0 {
            match reader {
                Reader::Events(sse) => sse.push(&mut tap.meter, bytes),
                Reader::Json(buffer) => buffer.push(bytes),
            }
        }
    }

    fn end(&mut self, interrupted: bool) {
        let Some((mut tap, reader)) = self.0.take() else {
            return;
        };
        if interrupted {
            tap.meter.incomplete();
        }
        match reader {
            Reader::Events(sse) => sse.finish(&mut tap.meter),
            Reader::Json(mut buffer) => {
                if !interrupted && let Some(bytes) = buffer.take() {
                    tap.meter.bytes(Part::Response, &bytes);
                }
            }
        }
        tap.publish();
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end(true);
    }
}
