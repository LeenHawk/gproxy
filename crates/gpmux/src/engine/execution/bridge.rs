//! A Responses WebSocket for targets without one. Every response.create is an
//! HTTP call with its own target, retries and settlement.
//!
//! Requests of one `stream_id` run in order, those without one form a stream
//! of their own. Streams share nothing but the turns of the connection, so a
//! response can continue any of them. The connection polls its responses
//! itself: nothing is read from an upstream that the client does not take.
use super::{
    Session,
    history::{Fields, Items, Local, Slot, Thread},
};
use crate::{
    Error, Route,
    config::Manager,
    convert::state::response_id,
    engine::{duplex::payload, settlement::UNSETTLED},
    protocol::{
        DuplexOperation, HttpOperation, Operation,
        operation::openai::{Responses, ResponsesWebSocket},
    },
    resource,
    transport::{Frame, Handshake, Incoming, Message},
};
use buffer::{Buffers, Change};
use bytes::Bytes;
use control::{Action, COMPLETED, Control, NOT_FOUND, Steer};
use failure::Failure;
use futures_util::{
    StreamExt,
    future::BoxFuture,
    stream::{self, FuturesUnordered},
};
use http::{
    HeaderMap, HeaderValue,
    header::{ACCEPT, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, UPGRADE},
};
use serde::Serialize;
use serde_json::{
    Value, json,
    value::{RawValue, to_raw_value},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use turn::Turn;

mod buffer;
mod calls;
mod control;
mod failure;
mod response;
mod segment;
mod turn;

pub(super) const SOCKET: Operation = ResponsesWebSocket::OPERATION;
pub(super) const HTTP: Operation = Responses::OPERATION;

/// Streams with a response that runs or waits for the client.
const STREAMS: usize = 16;
/// Requests of one stream, and controls of one response, that wait.
const QUEUE: usize = 8;
/// Finished responses that a late control is told apart by.
const FINISHED: usize = 256;

/// None for requests that name no stream.
type StreamId = Option<String>;

/// A request with its audio, which counts for as long as the permits are held.
pub(super) type Expanded = (Frame, Vec<OwnedSemaphorePermit>);

#[derive(Default)]
pub(super) struct Status {
    /// A request runs or waits in the stream.
    pub running: bool,
    /// The bridge has buffers of the stream.
    pub buffered: bool,
}

enum Input {
    Event(Frame),
    Status(StreamId, oneshot::Sender<Status>),
    Expand(StreamId, Frame, oneshot::Sender<Expanded>),
}

/// The way into the bridge. Whatever one stream sends or asks is handled in
/// this order. Nothing is once the connection has ended.
pub(super) struct Entry {
    input: mpsc::Sender<Input>,
    active: Arc<AtomicUsize>,
}

impl Entry {
    pub async fn send(&self, event: Frame) {
        let _ = self.input.send(Input::Event(event)).await;
    }

    pub async fn status(&self, stream: &StreamId) -> Status {
        let (reply, status) = oneshot::channel();
        let _ = self.input.send(Input::Status(stream.clone(), reply)).await;
        status.await.unwrap_or_default()
    }

    /// Put buffered audio into a request for another upstream. None if the
    /// bridge has refused it.
    pub async fn expand(&self, stream: &StreamId, create: Frame) -> Option<Expanded> {
        let (reply, expanded) = oneshot::channel();
        let input = Input::Expand(stream.clone(), create, reply);
        let _ = self.input.send(input).await;
        expanded.await.ok()
    }

    pub fn is_idle(&self) -> bool {
        self.input.capacity() == self.input.max_capacity()
            && self.active.load(Ordering::Acquire) == 0
    }
}

pub(super) fn open(
    session: Session,
    manager: Option<Manager>,
    route: Route,
    handshake: Handshake,
) -> (Entry, Incoming<Frame>) {
    let mut headers = handshake.headers;
    let socket_only: Vec<_> = headers
        .keys()
        .filter(|name| name.as_str().starts_with("sec-websocket-"))
        .cloned()
        .chain([CONNECTION, UPGRADE, CONTENT_LENGTH])
        .collect();
    for name in socket_only {
        headers.remove(name);
    }
    let beta = headers.get("openai-beta").and_then(|v| v.to_str().ok());
    if beta.is_some_and(|v| v.starts_with("responses_websockets")) {
        headers.remove("openai-beta");
    }
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    let limit = session.runtime.config.document_limit;
    let (sender, input) = mpsc::channel(1);
    // One event in advance. Every other response waits with its next one.
    let (output, events) = mpsc::channel(1);
    let active = Arc::new(AtomicUsize::new(0));
    let entry = Entry {
        input: sender,
        active: active.clone(),
    };
    let bridge = Bridge {
        shared: Arc::new(Shared {
            local: Local::new(limit),
            session,
            manager,
            route,
            headers,
        }),
        input,
        output,
        events,
        // A request can be as long as a document, and is kept while it runs.
        buffer: Arc::new(Semaphore::new(
            limit
                .saturating_mul(2)
                .min(u32::MAX as usize)
                .min(Semaphore::MAX_PERMITS),
        )),
        buffers: Buffers::new(limit),
        lanes: HashMap::new(),
        active,
        running: FuturesUnordered::new(),
        finished: VecDeque::new(),
        ready: VecDeque::new(),
        closed: false,
    };
    let incoming = stream::unfold(bridge, |mut bridge| async move {
        let frame = bridge.next().await?;
        Some((Ok(frame), bridge))
    });
    (entry, Box::pin(incoming))
}

/// What the responses of a connection have in common.
struct Shared {
    session: Session,
    manager: Option<Manager>,
    /// The model and resources vary with each request.
    route: Route,
    headers: HeaderMap,
    local: Local,
}

impl Shared {
    /// Bound to the current configuration.
    fn session(&self) -> Session {
        let mut session = self.session.clone();
        if let Some(manager) = &self.manager {
            session.runtime = manager.snapshot().runtime.clone();
        }
        session
    }
}

struct Bridge {
    shared: Arc<Shared>,
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Output>,
    events: mpsc::Receiver<Output>,
    buffer: Arc<Semaphore>,
    buffers: Buffers,
    /// Only streams with a running turn.
    lanes: HashMap<StreamId, Lane>,
    /// How many there are, for the other side.
    active: Arc<AtomicUsize>,
    running: FuturesUnordered<BoxFuture<'static, Ended>>,
    finished: VecDeque<String>,
    ready: VecDeque<Frame>,
    closed: bool,
}

type Ended = (StreamId, mpsc::Receiver<Control>);

struct Lane {
    queue: VecDeque<Create>,
    controls: mpsc::Sender<Control>,
    /// Known once the client was told.
    response: Option<String>,
}

struct Create {
    stream: StreamId,
    previous: Option<String>,
    model: Option<String>,
    generate: bool,
    fields: Fields,
    permits: Vec<OwnedSemaphorePermit>,
    /// The steering that this request carries out.
    origin: Option<Steer>,
}

struct Output {
    text: String,
    created: Option<(StreamId, String)>,
}

impl Bridge {
    async fn next(&mut self) -> Option<Frame> {
        loop {
            if let Some(frame) = self.ready.pop_front() {
                return Some(frame);
            }
            if self.closed {
                return None;
            }
            tokio::select! {
                biased;
                Some(output) = self.events.recv() => self.deliver(output),
                Some((stream, controls)) = self.running.next(), if !self.running.is_empty() => {
                    self.ended(stream, controls);
                }
                // Read on while responses run, or they could not be controlled.
                frame = self.input.recv() => match frame {
                    Some(Input::Event(Frame::Data(message))) => self.receive(&message),
                    Some(Input::Event(close)) => {
                        self.ready.push_back(close);
                        self.closed = true;
                    }
                    Some(Input::Status(stream, reply)) => {
                        self.buffers.expire();
                        let _ = reply.send(Status {
                            running: self.lanes.contains_key(&stream),
                            buffered: self.buffers.holds(&stream),
                        });
                    }
                    Some(Input::Expand(stream, create, reply)) => {
                        if let Some(expanded) = self.expand(&stream, create) {
                            let _ = reply.send(expanded);
                        }
                    }
                    None => self.closed = true,
                },
                () = self.buffers.expired() => self.buffers.expire(),
            }
            if self.closed {
                // Unfinished calls are cancelled and settled without waiting.
                self.running.clear();
                self.lanes.clear();
                self.buffers.clear();
            }
            self.active.store(self.lanes.len(), Ordering::Release);
        }
    }

    fn deliver(&mut self, output: Output) {
        if let Some((stream, id)) = output.created
            && let Some(lane) = self.lanes.get_mut(&stream)
            && let Some(steered) = lane.response.replace(id)
        {
            self.finish(steered);
        }
        let text = Message::Text(output.text);
        self.ready.push_back(Frame::Data(text));
    }

    fn finish(&mut self, id: String) {
        if self.finished.len() == FINISHED {
            self.finished.pop_front();
        }
        self.finished.push_back(id);
    }

    fn ended(&mut self, stream: StreamId, mut controls: mpsc::Receiver<Control>) {
        // Its last event comes before the answers to late controls.
        while let Ok(output) = self.events.try_recv() {
            self.deliver(output);
        }
        while let Ok(control) = controls.try_recv() {
            let message = "the response has already completed";
            let event = control.refusal(COMPLETED, message, 0);
            self.send(&stream, event);
        }
        let Some(mut lane) = self.lanes.remove(&stream) else {
            return;
        };
        if let Some(id) = lane.response.take() {
            self.finish(id);
        }
        if let Some(create) = lane.queue.pop_front() {
            self.start(create, lane.queue);
        }
    }

    fn start(&mut self, create: Create, queue: VecDeque<Create>) {
        let (sender, controls) = mpsc::channel(QUEUE);
        let stream = create.stream.clone();
        let unsettled = Arc::new(watch::Sender::new(()));
        let turn = Turn {
            shared: self.shared.clone(),
            stream: stream.clone(),
            controls,
            output: self.output.clone(),
            unsettled: unsettled.clone(),
        };
        let turn = UNSETTLED.scope(unsettled, turn.run(create));
        self.running.push(Box::pin(turn));
        let lane = Lane {
            queue,
            controls: sender,
            response: None,
        };
        self.lanes.insert(stream, lane);
    }

    fn send(&mut self, stream: &StreamId, mut event: Value) {
        if let Some(id) = stream {
            event["stream_id"] = id.as_str().into();
        }
        let text = Message::Text(event.to_string());
        self.ready.push_back(Frame::Data(text));
    }

    fn refuse(&mut self, stream: &StreamId, failure: Failure) {
        self.send(stream, failure.into_event());
    }

    fn receive(&mut self, message: &Message) {
        let bytes = match message {
            Message::Text(text) => text.as_bytes(),
            Message::Binary(bytes) => bytes,
        };
        let Ok(mut fields) = serde_json::from_slice::<Fields>(bytes) else {
            return self.refuse(&None, Failure::invalid("not a valid event"));
        };
        let mut text = |name: &str| {
            let field = fields.remove(name)?;
            serde_json::from_str::<Option<String>>(field.get()).transpose()
        };
        let kind = text("type").and_then(Result::ok).unwrap_or_default();
        // A stream that is not understood must not be taken for another one.
        let stream = match text("stream_id").transpose() {
            Ok(stream) if stream.as_deref().is_none_or(is_stream) => stream,
            _ => return self.refuse(&None, Failure::invalid("invalid stream_id")),
        };
        if let Some(change) = Change::read(&kind) {
            let event = self.buffers.change(change, &stream, fields, bytes.len());
            return self.send(&stream, event);
        }
        let permit = u32::try_from(bytes.len())
            .ok()
            .and_then(|size| self.buffer.clone().try_acquire_many_owned(size).ok());
        let Some(permit) = permit else {
            let message = "too much input is waiting on this connection";
            let failure = Failure::new(429, "rate_limit_exceeded", message);
            return self.refuse(&stream, failure);
        };
        let action = match kind.as_str() {
            "response.create" => return self.create(stream, fields, permit),
            "response.interrupt" => Action::Interrupt,
            "response.steer" => Action::Steer,
            "response.inject" => Action::Inject,
            _ => {
                let message = format!("{kind} is not supported by the selected upstream");
                let failure = Failure::new(400, "unsupported_event", &message);
                return self.refuse(&stream, failure);
            }
        };
        let name = match action {
            Action::Steer => "previous_response_id",
            _ => "response_id",
        };
        let Some(Ok(response)) = text(name) else {
            let failure = Failure::invalid(&format!("{name} is required"));
            return self.refuse(&stream, failure);
        };
        if action == Action::Interrupt
            && fields
                .get("mode")
                .is_some_and(|mode| mode.get() != "\"discard_partial_items\"")
        {
            let failure = Failure::invalid("unknown interrupt mode");
            return self.refuse(&stream, failure);
        }
        let control = Control {
            action,
            response,
            input: fields.remove("input"),
            permit,
        };
        if control.input.as_deref().is_some_and(buffer::is_referenced) {
            let message = "only response.create can refer to a buffer";
            let event = control.refusal("invalid_event", message, 0);
            return self.send(&stream, event);
        }
        self.control(stream, control);
    }

    fn create(&mut self, stream: StreamId, mut fields: Fields, permit: OwnedSemaphorePermit) {
        let mut text = |name: &str| {
            let field = fields.remove(name)?;
            serde_json::from_str::<Option<String>>(field.get()).transpose()
        };
        let (Ok(previous), Ok(model)) = (
            text("previous_response_id").transpose(),
            text("model").transpose(),
        ) else {
            let message = "expected text in model and previous_response_id";
            return self.refuse(&stream, Failure::invalid(message));
        };
        let refused = match self.lanes.get(&stream) {
            Some(lane) if lane.queue.len() >= QUEUE => {
                Some("too many requests wait in this stream")
            }
            None if self.lanes.len() >= STREAMS => {
                Some("too many streams are active on this connection")
            }
            _ => None,
        };
        if let Some(message) = refused {
            let failure = Failure::new(429, "rate_limit_exceeded", message);
            return self.refuse(&stream, failure);
        }
        let size = permit.num_permits();
        let mut permits = match self.buffers.expand(&stream, &mut fields, size) {
            Ok(permits) => permits,
            Err(event) => return self.send(&stream, event),
        };
        permits.push(permit);
        let generate = fields.remove("generate");
        fields.remove("event_id");
        let create = Create {
            stream,
            previous,
            model: model.or_else(|| self.shared.route.model.clone()),
            generate: generate.is_none_or(|v| v.get() != "false"),
            fields,
            permits,
            origin: None,
        };
        match self.lanes.get_mut(&create.stream) {
            Some(lane) => lane.queue.push_back(create),
            None => self.start(create, VecDeque::new()),
        }
    }

    fn expand(&mut self, stream: &StreamId, create: Frame) -> Option<Expanded> {
        let bytes = payload(&create)?;
        let Ok(mut fields) = serde_json::from_slice::<Fields>(bytes) else {
            self.refuse(stream, Failure::invalid("not a valid event"));
            return None;
        };
        match self.buffers.expand(stream, &mut fields, bytes.len()) {
            Ok(permits) if permits.is_empty() => Some((create, permits)),
            Ok(permits) => {
                let text = raw(&fields).to_string();
                Some((Frame::Data(Message::Text(text)), permits))
            }
            Err(event) => {
                self.send(stream, event);
                None
            }
        }
    }

    /// Hand a control to the turn that runs the response. It can only name a
    /// response of this connection, and of its own stream if it names one.
    fn control(&mut self, stream: StreamId, control: Control) {
        let mut owners = self.lanes.iter().filter(|(id, lane)| {
            lane.response.as_ref() == Some(&control.response)
                && (stream.is_none() || **id == stream)
        });
        // Upstreams can repeat their IDs. Never pick one of several responses.
        let owner = match (owners.next(), owners.next()) {
            (Some((id, lane)), None) => Some((id.clone(), lane.controls.clone())),
            _ => None,
        };
        let Some((owner, controls)) = owner else {
            let (code, message) = if self.finished.contains(&control.response) {
                (COMPLETED, "the response has already completed")
            } else {
                (NOT_FOUND, "the response does not run in this stream")
            };
            let event = control.refusal(code, message, 0);
            return self.send(&stream, event);
        };
        if let Err(error) = controls.try_send(control) {
            let message = "too many events wait for this response";
            let event = error
                .into_inner()
                .refusal("rate_limit_exceeded", message, 0);
            self.send(&owner, event);
        }
    }
}

fn is_stream(id: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"_.-".contains(&b);
    (1..=256).contains(&id.len()) && id.bytes().all(allowed)
}

/// Name the stream of an event without decoding it.
fn tagged(stream: Option<&str>, event: &Bytes) -> Option<String> {
    let text = std::str::from_utf8(event).ok()?;
    let Some(stream) = stream else {
        return Some(text.to_owned());
    };
    let fields = text.trim_start().strip_prefix('{')?;
    let comma = if fields.trim_start().starts_with('}') {
        ""
    } else {
        ","
    };
    Some(format!("{{\"stream_id\":\"{stream}\"{comma}{fields}"))
}

fn raw(value: &impl Serialize) -> Box<RawValue> {
    to_raw_value(value).expect("plain JSON values")
}

fn fields(body: &[u8]) -> Result<Fields, Error> {
    serde_json::from_slice(body).map_err(|_| crate::api::invalid("body", "invalid JSON"))
}

/// Keep the input for the next request without asking an upstream.
async fn warm(
    session: Session,
    local: Local,
    route: Route,
    previous: Option<String>,
    body: Bytes,
    store: bool,
) -> Result<Value, Error> {
    let deadline = session.begin()?;
    let verified = tokio::time::timeout_at(deadline, session.check_local(&route))
        .await
        .map_err(|_| Error::Limit)??;
    let archive = session.archive(&verified, Some(local));
    let held = crate::engine::routing::references(&body)?;
    for resource in &held {
        if let crate::Resource::Conversation(id) = resource
            && super::conversation::issued(id)
        {
            super::conversation::open(&archive.records, id).await?;
        } else if crate::engine::routing::bound(
            &*session.runtime.cache,
            &verified.caller.identity,
            resource,
        )
        .await?
        .is_none()
        {
            return Err(Error::Resource(resource::Error::NotFound));
        }
    }
    if !held.is_empty() {
        return Err(crate::api::invalid(
            "input",
            "generate: false cannot refer to a conversation or an item",
        ));
    }
    let slot = Slot::default();
    let thread = Thread::open(archive, previous.as_deref(), store, true, &[], slot).await?;
    let created_at = super::now_ms() / 1000;
    let id = response_id();
    let response = json!({
        "id": id,
        "object": "response",
        "created_at": created_at,
        "completed_at": created_at,
        "status": "completed",
        "model": route.model,
        "previous_response_id": previous,
        "store": thread.stored(),
        "output": [],
        "error": null,
        "incomplete_details": null,
        "usage": {
            "input_tokens": 0,
            "input_tokens_details": { "cached_tokens": 0 },
            "output_tokens": 0,
            "output_tokens_details": { "reasoning_tokens": 0 },
            "total_tokens": 0,
        },
    });
    let bytes = response.to_string();
    thread.warm(&body, &id, bytes.as_bytes()).await?;
    Ok(response)
}
