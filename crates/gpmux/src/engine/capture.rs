//! Passive observation of the caller's exchange or the actual channel traffic.
//! The final callback runs inline and must only enqueue work, including on drop.
//! Parsing, redaction of payloads, compression and storage belong to the writer.
use crate::{
    observability::{
        BodyCapture, CaptureConfig, Direction, ErrorInfo, Exchange, Format, FrameData,
        HttpExchange, Outcome, Record, Redactor,
    },
    protocol::OperationKind,
    transport::{Body, Frame, Message, Request, Response, Socket},
};
use futures_util::{SinkExt, stream::poll_fn};
use http::{
    HeaderMap,
    header::{CONTENT_ENCODING, CONTENT_TYPE},
};
use std::{
    fmt::Display,
    future::ready,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
};
use web_time::{SystemTime, UNIX_EPOCH};

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// The frame buffers can still contain secrets. Only the writer may inspect
/// them, using this capture's redactor before storing or sharing content.
pub struct Captured {
    pub record: Record,
    pub bodies: Vec<BodyCapture>,
    pub redactor: Redactor,
}

type Finish = Box<dyn FnOnce(Captured) + Send>;

struct Pending {
    capture: Captured,
    finish: Finish,
    sequence: u64,
    limit: Option<usize>,
    metadata: bool,
    started: bool,
}

impl Pending {
    fn http(&mut self) -> Option<&mut HttpExchange> {
        match &mut self.capture.record.exchange {
            Exchange::Http(h) | Exchange::WebSocket { handshake: h, .. } => Some(h),
            Exchange::Turn { .. } => None,
        }
    }
    fn add_body(&mut self, direction: Direction, format: Format) -> Option<usize> {
        let limit = self.limit?;
        let turn = match self.capture.record.exchange {
            Exchange::Turn { ordinal, .. } => ordinal,
            _ => 0,
        };
        let bodies = &mut self.capture.bodies;
        let index = bodies.len();
        bodies.push(BodyCapture::new(direction, turn, format, limit));
        Some(index)
    }
    fn error(&mut self, error: &dyn Display) {
        self.capture.record.error = Some(ErrorInfo {
            kind: "transport".into(),
            message: self.capture.redactor.text(&error.to_string()),
        });
    }
    fn push(&mut self, index: Option<usize>, response: bool, data: impl FnOnce() -> FrameData) {
        if index.is_none() && (!response || self.capture.record.first_byte_at_ms.is_some()) {
            return;
        }
        let time = now_ms();
        if response {
            self.capture.record.first_byte_at_ms.get_or_insert(time);
        }
        if let Some(index) = index {
            self.capture.bodies[index].push(self.sequence, time, data());
            self.sequence += 1;
        }
    }
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Option<Pending>>>);

impl Shared {
    fn with(&self, action: impl FnOnce(&mut Pending)) {
        if let Some(pending) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            action(pending);
        }
    }
    fn finish(&self, outcome: Outcome) {
        let pending = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut p) = pending {
            if !p.started {
                return;
            }
            let record = &mut p.capture.record;
            record.finish(
                if record.outcome == Outcome::Failed {
                    Outcome::Failed
                } else {
                    outcome
                },
                now_ms(),
            );
            if !p.metadata {
                p.capture.record = p.capture.record.without_metadata();
            }
            (p.finish)(p.capture);
        }
    }
}

/// Pass one instance to an upstream attempt or wrap a downstream request and
/// response with the same methods. Dropping it before a reply marks cancellation.
pub struct Capture(Option<Shared>);

impl Capture {
    pub fn start(
        config: CaptureConfig,
        record: Record,
        redactor: Redactor,
        limit_per_body: usize,
        finish: impl FnOnce(Captured) + Send + 'static,
    ) -> Option<Self> {
        let policy = config.side(record.side);
        if !policy.enabled() {
            return None;
        }
        let started = record.side == crate::observability::Side::Downstream
            || matches!(record.exchange, Exchange::Turn { .. });
        let pending = Pending {
            started,
            capture: Captured {
                record,
                redactor,
                bodies: Vec::new(),
            },
            finish: Box::new(finish),
            sequence: 0,
            limit: policy.body.then_some(limit_per_body),
            metadata: policy.metadata,
        };
        Some(Self(Some(Shared(Arc::new(Mutex::new(Some(pending)))))))
    }

    pub(super) fn upstream(&self, target: &crate::engine::Target) {
        self.shared().with(|p| {
            let record = &mut p.capture.record;
            record.operation = Some(target.operation.kind().as_str().to_owned());
            if p.metadata {
                record.model.clone_from(&target.model);
                record.provider = Some(target.provider.clone());
                record.credential_id = Some(target.credential_id.clone());
            }
        });
    }

    pub fn request_head<B>(&self, base: &str, request: &Request<B>) {
        self.shared().with(|p| {
            p.started = true;
            // Both secret creation endpoints return a bearer in a generic "value" field.
            if p.capture.record.operation.as_deref().is_some_and(|name| {
                name == OperationKind::CreateRealtimeClientSecret.as_str()
                    || name == OperationKind::CreateRealtimeTranslationClientSecret.as_str()
            }) || request
                .path
                .trim_end_matches('/')
                .ends_with("/client_secrets")
            {
                p.limit = None;
            }
            if !p.metadata {
                return;
            }
            let mut url = format!("{}{}", base.trim_end_matches('/'), request.path);
            if let Some(query) = &request.query {
                url.push('?');
                url.push_str(query);
            }
            let head =
                HttpExchange::new(&p.capture.redactor, &request.method, &url, &request.headers);
            if let Some(http) = p.http() {
                *http = head;
            }
        });
    }

    pub fn request(&self, base: &str, request: &mut Request) {
        self.request_head(base, request);
        self.shared()
            .watch_http(&request.headers, &mut request.body, false);
    }

    pub fn response_head<B>(&self, reply: &Response<B>) {
        self.shared().with(|p| {
            if reply.status.is_client_error() || reply.status.is_server_error() {
                p.capture.record.outcome = Outcome::Failed;
            }
            if p.metadata {
                let headers = p.capture.redactor.headers(&reply.headers);
                if let Some(http) = p.http() {
                    http.status = Some(reply.status.as_u16());
                    http.response_headers = headers;
                }
            }
        });
    }

    pub fn response(mut self, reply: &mut Response) {
        self.response_head(reply);
        self.0
            .take()
            .unwrap()
            .watch_http(&reply.headers, &mut reply.body, true);
    }

    /// The exchange ended without a reply.
    pub fn fail(mut self, error: &dyn Display) {
        let shared = self.0.take().unwrap();
        shared.with(|p| p.error(error));
        shared.finish(Outcome::Failed);
    }

    fn shared(&self) -> &Shared {
        self.0.as_ref().unwrap()
    }

    /// Both socket halves share the sequence counter. The incoming side owns
    /// completion; a close in either direction finishes a WebSocket record.
    pub fn socket(mut self, socket: Socket) -> Socket {
        let shared = self.0.take().unwrap();
        let mut request = None;
        let mut response = None;
        shared.with(|p| {
            request = p.add_body(Direction::Request, Format::WebSocket);
            response = p.add_body(Direction::Response, Format::WebSocket);
        });
        let Socket {
            mut incoming,
            outgoing,
        } = socket;
        let upload = shared.clone();
        let outgoing = outgoing.with(move |frame: Frame| {
            upload.frame(request, false, &frame);
            ready(Ok(frame))
        });
        let mut guard = Transfer {
            shared,
            index: response,
            response: true,
            ended: false,
        };
        let incoming = poll_fn(move |cx| {
            let next = incoming.as_mut().poll_next(cx);
            match &next {
                Poll::Ready(Some(Ok(frame))) => guard.shared.frame(response, true, frame),
                Poll::Ready(Some(Err(error))) => guard.fail(error),
                Poll::Ready(None) => guard.end(Outcome::Succeeded),
                Poll::Pending => {}
            }
            next
        });
        Socket {
            incoming: Box::pin(incoming),
            outgoing: Box::pin(outgoing),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(shared) = self.0.take() {
            shared.finish(Outcome::Cancelled);
        }
    }
}

impl Shared {
    fn watch_http(&self, headers: &HeaderMap, body: &mut Body, response: bool) {
        let mut index = None;
        self.with(|p| {
            if p.limit.is_some() && !headers.contains_key(CONTENT_ENCODING) {
                let format = Format::from_content_type(
                    headers.get(CONTENT_TYPE).and_then(|h| h.to_str().ok()),
                );
                index = p.add_body(
                    if response {
                        Direction::Response
                    } else {
                        Direction::Request
                    },
                    format,
                );
            }
        });
        if index.is_none() && !response {
            return;
        }
        match body {
            Body::Complete(bytes) => {
                self.with(|p| {
                    p.push(index, response && !bytes.is_empty(), || {
                        FrameData::Data(bytes.clone())
                    })
                });
                if response {
                    self.finish(Outcome::Succeeded);
                }
            }
            Body::Stream(stream) => {
                let mut guard = Transfer {
                    shared: self.clone(),
                    index,
                    response,
                    ended: false,
                };
                let mut input = std::mem::replace(stream, Box::pin(futures_util::stream::empty()));
                *stream = Box::pin(poll_fn(move |cx| {
                    let next = input.as_mut().poll_next(cx);
                    match &next {
                        Poll::Ready(Some(Ok(bytes))) if !bytes.is_empty() => guard
                            .shared
                            .with(|p| p.push(index, response, || FrameData::Data(bytes.clone()))),
                        Poll::Ready(Some(Err(error))) => guard.fail(error),
                        Poll::Ready(None) => guard.end(Outcome::Succeeded),
                        _ => {}
                    }
                    next
                }));
            }
        }
    }

    fn frame(&self, index: Option<usize>, response: bool, frame: &Frame) {
        self.with(|p| {
            p.push(index, response, || match frame {
                Frame::Data(Message::Text(s)) => FrameData::Data(s.clone().into()),
                Frame::Data(Message::Binary(b)) => FrameData::Binary(b.clone()),
                Frame::Close(close) => FrameData::Close {
                    code: close.as_ref().map_or(1005, |c| c.code),
                    reason: close
                        .as_ref()
                        .map_or_else(String::new, |c| c.reason.clone()),
                },
            });
            if let Frame::Close(close) = frame
                && let Exchange::WebSocket { close_code, .. } = &mut p.capture.record.exchange
            {
                *close_code = close.as_ref().map(|c| c.code);
            }
        });
        if matches!(frame, Frame::Close(_)) {
            self.finish(Outcome::Succeeded);
        }
    }
}

struct Transfer {
    shared: Shared,
    index: Option<usize>,
    response: bool,
    ended: bool,
}

impl Transfer {
    fn fail(&mut self, error: &dyn Display) {
        self.shared.with(|p| p.error(error));
        self.end(Outcome::Failed);
    }

    fn end(&mut self, outcome: Outcome) {
        if self.ended {
            return;
        }
        self.ended = true;
        if outcome != Outcome::Succeeded
            && let Some(i) = self.index
        {
            self.shared.with(|p| p.capture.bodies[i].interrupt());
        }
        if self.response {
            self.shared.finish(outcome);
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.end(Outcome::Cancelled);
    }
}
