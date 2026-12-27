//! Passive observation of the caller's exchange or the actual channel traffic.
//! The final callback runs inline and must only enqueue work, including on drop.
//! Only output and turn metadata is inspected inline. The writer handles body
//! redaction, semantic splitting, compression and storage.
use super::turns::Turns;
use crate::{
    observability::{
        Action, BodyCapture, CaptureBudget, CaptureConfig, Direction, ErrorInfo, ErrorKind,
        Exchange, Format, FrameData, HttpExchange, Outcome, OutputReader, Record, Redactor, Signal,
        Stage,
    },
    protocol::{Dialect, OperationKind},
    transport::{Body, Frame, Message, Request, Response, Socket, StreamError},
};
use futures_util::{Sink, stream::poll_fn};
use http::{
    HeaderMap,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
};
use std::{
    fmt::Display,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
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
    pub turns: Vec<Record>,
    pub redactor: Redactor,
}

enum Finish {
    Once(Box<dyn FnOnce(Captured) + Send>),
    #[cfg(not(target_arch = "wasm32"))]
    Queue(super::log_writer::Delivery),
}

struct Pending {
    capture: Captured,
    finish: Finish,
    sequence: u64,
    limit: Option<usize>,
    budget: Option<CaptureBudget>,
    metadata: bool,
    started: bool,
    turns: Option<Box<Turns>>,

    joining_arguments: bool,
    binary_json: bool,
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
        bodies.push(
            BodyCapture::new(direction, turn, format, limit).with_budget(self.budget.clone()),
        );
        Some(index)
    }
    fn error(&mut self, stage: Stage, kind: ErrorKind, error: &dyn Display) {
        let record = &mut self.capture.record;
        if kind != ErrorKind::Cancelled {
            record.outcome = Outcome::Failed;
        }
        if !self.metadata {
            return;
        }
        record.error = Some(ErrorInfo {
            kind,
            stage: Some(stage),
            message: self.capture.redactor.text(&error.to_string()),
        });
        record.event(now_ms(), stage, Action::Failed { reason: kind });
    }

    fn traffic(&mut self, response: bool, len: u64, now: i64) {
        let record = &mut self.capture.record;
        if response {
            if len > 0 {
                record.first_byte_at_ms.get_or_insert(now);
            }
            record.traffic.response_bytes += len;
        } else {
            record.traffic.request_bytes += len;
        }
    }

    fn signal(&mut self, event: Signal, now: i64) {
        if event.output {
            self.capture.record.timing.output(now);
        }
        if event.error {
            self.error(
                Stage::Download,
                ErrorKind::Upstream,
                &"upstream error event",
            );
        }
        self.joining_arguments |= event.arguments;
    }

    fn http_chunk(
        &mut self,
        index: Option<usize>,
        response: bool,
        bytes: &bytes::Bytes,
        reader: &mut Option<OutputReader>,
    ) {
        let now = now_ms();
        self.traffic(response, bytes.len() as u64, now);
        let boundary = reader
            .as_mut()
            .is_some_and(|reader| reader.push(bytes, |e| self.signal(e, now)));
        if let Some(index) = index {
            self.capture.bodies[index].push_lazy(self.sequence, now, None, bytes.len(), || {
                FrameData::Data(bytes.clone())
            });
            self.sequence += 1;
            // Splitting tool arguments or a configured secret between two
            // encoders defeats redaction. Keep those replies together.
            if boundary
                && !self.joining_arguments
                && !self.capture.redactor.has_secrets()
                && self.capture.bodies[index].retained_bytes() >= 65536
            {
                self.checkpoint();
            }
        }
    }

    fn checkpoint(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Finish::Queue(queue) = &mut self.finish {
            queue.progress(&mut self.capture, self.metadata);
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
            let now = now_ms();
            if p.metadata
                && let Some(turns) = p.turns.take()
            {
                p.capture.turns.extend(turns.finish(
                    &p.capture.record,
                    now,
                    outcome == Outcome::Failed || p.capture.record.outcome == Outcome::Failed,
                ));
            }
            p.capture.bodies.retain(|b| !b.is_empty_tail());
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
            match p.finish {
                Finish::Once(f) => f(p.capture),
                #[cfg(not(target_arch = "wasm32"))]
                Finish::Queue(queue) => queue.finish(p.capture),
            }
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
        Self::open(
            config,
            record,
            redactor,
            limit_per_body,
            None,
            Finish::Once(Box::new(finish)),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn segmented(
        budget: CaptureBudget,
        config: CaptureConfig,
        record: Record,
        redactor: Redactor,
        limit: usize,
        queue: super::log_writer::Delivery,
    ) -> Option<Self> {
        Self::open(
            config,
            record,
            redactor,
            limit,
            Some(budget),
            Finish::Queue(queue),
        )
    }

    fn open(
        config: CaptureConfig,
        record: Record,
        redactor: Redactor,
        limit_per_body: usize,
        budget: Option<CaptureBudget>,
        finish: Finish,
    ) -> Option<Self> {
        let policy = config.side(record.side);
        if !policy.enabled() {
            return None;
        }
        let started = record.side == crate::observability::Side::Downstream
            || matches!(record.exchange, Exchange::Turn { .. });
        let pending = Pending {
            started,
            budget,
            turns: None,
            joining_arguments: false,
            binary_json: record.operation.as_deref() == Some(OperationKind::ConnectLive.as_str()),
            capture: Captured {
                record,
                redactor,
                bodies: Vec::new(),
                turns: Vec::new(),
            },
            finish,
            sequence: 0,
            limit: policy.body.then_some(limit_per_body),
            metadata: policy.metadata,
        };
        Some(Self(Some(Shared(Arc::new(Mutex::new(Some(pending)))))))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn mappings(&self) -> crate::convert::Applied {
        let shared = self.shared().clone();
        crate::convert::Applied::observe(move |mapping| {
            shared.with(|p| {
                if p.capture.record.trace.is_some() {
                    let step = p.capture.redactor.text(&mapping.to_string());
                    p.capture
                        .record
                        .event(now_ms(), Stage::Conversion, Action::Converted { step });
                }
            });
        })
    }

    /// A lazy event builder keeps disabled tracing off the request path.
    pub fn trace(&self, stage: Stage, make: impl FnOnce(&Redactor) -> Action) {
        self.shared().with(|p| {
            if p.capture.record.trace.is_some() {
                let action = make(&p.capture.redactor);
                p.capture.record.event(now_ms(), stage, action);
            }
        });
    }

    pub(super) fn rewrites<'a>(&self, rules: impl Iterator<Item = &'a str>) {
        self.shared().with(|p| {
            if p.capture.record.trace.is_some() {
                for name in rules {
                    p.capture.record.event(
                        now_ms(),
                        Stage::RequestRewrite,
                        Action::Rewrite {
                            rule: p.capture.redactor.text(name),
                        },
                    );
                }
            }
        });
    }

    pub fn output(&self, at_ms: i64) {
        self.shared()
            .with(|p| p.capture.record.timing.output(at_ms));
    }

    /// The reply is complete but reports a failure of its own.
    pub(crate) fn refused(&self, error: &dyn Display) {
        self.shared()
            .with(|p| p.error(Stage::Download, ErrorKind::Upstream, error));
    }

    /// Mark a downstream Gemini Live connection whose binary frames are JSON.
    pub fn socket_dialect(&self, dialect: Dialect) {
        self.shared()
            .with(|p| p.binary_json = dialect == Dialect::Gemini);
    }

    pub(super) fn upstream(&self, target: &crate::engine::Target) {
        self.shared().with(|p| {
            p.binary_json = target.operation.dialect() == Dialect::Gemini;
            let record = &mut p.capture.record;
            record.operation = Some(target.operation.kind().as_str().to_owned());
            if p.metadata {
                record.model.clone_from(&target.model);
                record.provider = Some(target.provider.clone());
                record.credential_id = Some(target.credential_id.clone());
                record.event(now_ms(), Stage::Scheduling, Action::Selected);
            }
        });
    }

    pub fn request_head<B>(&self, base: &str, request: &Request<B>) {
        self.shared().with(|p| {
            p.started = true;
            p.capture.record.timing.sent_at_ms = Some(now_ms());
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
            p.capture.record.timing.headers_at_ms = Some(now_ms());
            if reply.status.is_client_error() || reply.status.is_server_error() {
                p.error(
                    Stage::ResponseHead,
                    ErrorKind::http(reply.status.as_u16()),
                    &reply.status,
                );
            }
            if p.metadata {
                let headers = p.capture.redactor.response_headers(&reply.headers);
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
    pub fn fail(self, error: &dyn Display) {
        self.fail_at(Stage::Connect, ErrorKind::Transport, error);
    }

    pub fn fail_at(mut self, stage: Stage, kind: ErrorKind, error: &dyn Display) {
        let shared = self.0.take().unwrap();
        shared.with(|p| p.error(stage, kind, error));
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
            if p.metadata && matches!(p.capture.record.exchange, Exchange::WebSocket { .. }) {
                p.turns = Some(Box::default());
            }
            request = p.add_body(Direction::Request, Format::WebSocket);
            response = p.add_body(Direction::Response, Format::WebSocket);
        });
        let Socket {
            mut incoming,
            outgoing,
        } = socket;
        let outgoing = Upload {
            inner: outgoing,
            shared: shared.clone(),
            index: request,
        };
        let mut guard = Transfer {
            shared,
            index: response,
            stage: Stage::WebSocket,
            response: true,
            ended: false,
        };
        let incoming = poll_fn(move |cx| {
            let next = incoming.as_mut().poll_next(cx);
            match &next {
                Poll::Ready(Some(Ok(frame))) => guard.shared.frame(response, true, frame),
                Poll::Ready(Some(Err(error))) => guard.fail(error),
                Poll::Ready(None) => guard.abnormal_eof(),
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
        let mut reader = None;
        let mut remaining = None;

        self.with(|p| {
            // Delivery has already confirmed EOF and settled before it hands
            // out the final declared byte. HTTP servers need not poll again.
            if response && p.capture.record.side == crate::observability::Side::Downstream {
                remaining = headers
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            }
            if headers.contains_key(CONTENT_ENCODING) || (!response && p.limit.is_none()) {
                return;
            }
            let format =
                Format::from_content_type(headers.get(CONTENT_TYPE).and_then(|h| h.to_str().ok()));
            if response && p.metadata {
                reader = OutputReader::new(&format);
            }
            index = p.add_body(
                if response {
                    Direction::Response
                } else {
                    Direction::Request
                },
                format,
            );
        });
        match body {
            Body::Complete(bytes) => {
                self.with(|p| p.http_chunk(index, response, bytes, &mut reader));
                if response {
                    self.end_events(&mut reader);
                    self.finish(Outcome::Succeeded);
                }
            }
            Body::Stream(_) if remaining == Some(0) => self.finish(Outcome::Succeeded),
            Body::Stream(stream) => {
                let mut guard = Transfer {
                    shared: self.clone(),
                    index,
                    response,
                    stage: if response {
                        Stage::Download
                    } else {
                        Stage::Upload
                    },
                    ended: false,
                };
                let mut input = std::mem::replace(stream, Box::pin(futures_util::stream::empty()));
                *stream = Box::pin(poll_fn(move |cx| {
                    let next = input.as_mut().poll_next(cx);
                    match &next {
                        Poll::Ready(Some(Ok(bytes))) if !bytes.is_empty() => {
                            guard
                                .shared
                                .with(|p| p.http_chunk(index, response, bytes, &mut reader));
                            if let Some(left) = remaining {
                                remaining = left.checked_sub(bytes.len() as u64);
                                if remaining == Some(0) {
                                    guard.shared.end_events(&mut reader);
                                    guard.end(Outcome::Succeeded);
                                }
                            }
                        }
                        Poll::Ready(Some(Err(error))) => guard.fail(error),
                        Poll::Ready(None) => {
                            guard.shared.end_events(&mut reader);
                            guard.end(Outcome::Succeeded);
                        }
                        _ => {}
                    }
                    next
                }));
            }
        }
    }

    fn end_events(&self, reader: &mut Option<OutputReader>) {
        if let Some(mut reader) = reader.take() {
            self.with(|p| {
                reader.push(b"\n\n", |s| p.signal(s, now_ms()));
            });
        }
    }

    fn frame(&self, index: Option<usize>, response: bool, frame: &Frame) {
        let now = now_ms();
        self.with(|p| {
            let inspect = p.turns.is_some() || (p.metadata && response);
            let (len, signal) = match frame {
                Frame::Data(Message::Text(s)) => {
                    (s.len(), inspect.then(|| Signal::message(s.as_bytes())))
                }
                Frame::Data(Message::Binary(bytes)) => (
                    bytes.len(),
                    (inspect && p.binary_json).then(|| Signal::message(bytes)),
                ),
                Frame::Close(close) => (close.as_ref().map_or(0, |c| c.reason.len() + 2), None),
            };
            p.traffic(response, len as u64, now);
            let mut turn = None;
            let mut completed = false;
            if let Some(signal) = signal {
                if response && signal.output {
                    p.capture.record.timing.output(now);
                }
                if let Some(turns) = &mut p.turns {
                    let direction = if response {
                        Direction::Response
                    } else {
                        Direction::Request
                    };
                    let (ordinal, finished) =
                        turns.observe(&p.capture.record, direction, signal, len as u64, now);
                    turn = ordinal;
                    if let Some(record) = finished {
                        completed = true;
                        if p.metadata {
                            p.capture.turns.push(record);
                        }
                    }
                }
            }
            if let Some(i) = index {
                p.capture.bodies[i].push_lazy(p.sequence, now, turn, len, || match frame {
                    Frame::Data(Message::Text(s)) => FrameData::Data(s.clone().into()),
                    Frame::Data(Message::Binary(b)) if p.binary_json => FrameData::Data(b.clone()),
                    Frame::Data(Message::Binary(b)) => FrameData::Binary(b.clone()),
                    Frame::Close(close) => FrameData::Close {
                        code: close.as_ref().map_or(1005, |c| c.code),
                        reason: close
                            .as_ref()
                            .map_or_else(String::new, |c| c.reason.clone()),
                    },
                });
                p.sequence += 1;
            }
            if let Frame::Close(close) = frame {
                let code = close.as_ref().map(|c| c.code);
                if let Exchange::WebSocket { close_code, .. } = &mut p.capture.record.exchange {
                    *close_code = code;
                }
                if let Some(code) = code
                    && !matches!(code, 1000 | 1001)
                {
                    p.error(Stage::WebSocket, ErrorKind::AbnormalClose, &code);
                }
            } else if completed && p.turns.as_ref().is_some_and(|t| t.idle()) {
                p.checkpoint();
            }
        });
        if matches!(frame, Frame::Close(_)) {
            self.finish(Outcome::Succeeded);
        }
    }

    fn failure(&self, stage: Stage, error: &StreamError) -> Outcome {
        let kind = match error {
            StreamError::Client(_) => ErrorKind::Client,
            StreamError::Upstream(_) => ErrorKind::Upstream,
            StreamError::Processing(_) => ErrorKind::Protocol,
            StreamError::Cancelled => ErrorKind::Cancelled,
        };
        self.with(|p| p.error(stage, kind, error));
        if matches!(kind, ErrorKind::Cancelled) {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        }
    }
}

struct Transfer {
    shared: Shared,
    index: Option<usize>,
    response: bool,
    stage: Stage,
    ended: bool,
}

impl Transfer {
    fn fail(&mut self, error: &StreamError) {
        let outcome = self.shared.failure(self.stage, error);
        self.end(outcome);
    }
    fn abnormal_eof(&mut self) {
        self.shared.with(|p| {
            p.error(
                Stage::WebSocket,
                ErrorKind::AbnormalClose,
                &"EOF without close frame",
            )
        });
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

struct Upload {
    inner: Pin<Box<dyn Sink<Frame, Error = StreamError> + Send>>,
    shared: Shared,
    index: Option<usize>,
}
impl Upload {
    fn report(&self, error: &StreamError) {
        let outcome = self.shared.failure(Stage::WebSocket, error);
        self.shared.finish(outcome);
    }
}
impl Sink<Frame> for Upload {
    type Error = StreamError;
    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.as_mut().poll_ready(cx).map_err(|e| {
            self.report(&e);
            e
        })
    }
    fn start_send(mut self: Pin<&mut Self>, frame: Frame) -> Result<(), Self::Error> {
        self.shared.frame(self.index, false, &frame);
        self.inner
            .as_mut()
            .start_send(frame)
            .inspect_err(|e| self.report(e))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.as_mut().poll_flush(cx).map_err(|e| {
            self.report(&e);
            e
        })
    }
    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.as_mut().poll_close(cx).map_err(|e| {
            self.report(&e);
            e
        })
    }
}
