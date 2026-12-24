//! A Responses WebSocket for targets without one. Every response.create is an
//! HTTP call with its own target, retries and settlement. The connection only
//! keeps the order of requests and the turns that must not be stored.
use super::{
    Session,
    history::{Local, Slot, Thread, event_type, fail, take},
};
use crate::{
    Call, Connection, Error, Reply, Route, StateError,
    config::Manager,
    convert::{
        codec::{Event, collect, events},
        state::response_id,
    },
    engine::{duplex::describe, metering::Format, upstream},
    protocol::{
        DuplexOperation, HttpOperation, Operation,
        operation::openai::{Responses, ResponsesWebSocket},
    },
    resource,
    transport::{Body, Frame, Handshake, Message, Request, Socket, StreamError},
};
use bytes::Bytes;
use futures_util::{StreamExt, sink, stream, stream::BoxStream};
use http::{
    HeaderMap, HeaderValue, Method,
    header::{ACCEPT, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, UPGRADE},
};
use serde_json::{
    Value, json,
    value::{RawValue, to_raw_value},
};
use std::collections::{BTreeMap, VecDeque};
use tokio::sync::mpsc;

pub(super) const SOCKET: Operation = ResponsesWebSocket::OPERATION;
pub(super) const HTTP: Operation = Responses::OPERATION;

/// Requests waiting for the running one. A connection has one response at a time.
const QUEUE: usize = 8;

pub(super) fn open(
    session: Session,
    manager: Option<Manager>,
    route: Route,
    handshake: Handshake,
) -> Connection {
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
    let (sender, input) = mpsc::channel(1);
    let bridge = Bridge {
        local: Local::new(session.runtime.config.document_limit),
        session,
        manager,
        route,
        headers,
        input,
        queue: VecDeque::new(),
        current: None,
        ready: VecDeque::new(),
        closed: false,
    };
    let incoming = stream::unfold(bridge, |mut bridge| async move {
        let frame = bridge.next().await?;
        Some((Ok(frame), bridge))
    });
    let outgoing = sink::unfold(sender, |sender, frame: Frame| async move {
        sender
            .send(frame)
            .await
            .map(|()| sender)
            .map_err(|_| StreamError::Cancelled)
    });
    Connection {
        target: None,
        subprotocol: None,
        socket: Socket {
            incoming: Box::pin(incoming),
            outgoing: Box::pin(outgoing),
        },
    }
}

struct Bridge {
    session: Session,
    manager: Option<Manager>,
    /// The model and resources vary with each request.
    route: Route,
    headers: HeaderMap,
    local: Local,
    input: mpsc::Receiver<Frame>,
    queue: VecDeque<Create>,
    current: Option<Current>,
    ready: VecDeque<Frame>,
    closed: bool,
}

struct Create {
    stream_id: Option<String>,
    previous: Option<String>,
    model: Option<String>,
    generate: bool,
    fields: BTreeMap<String, Box<RawValue>>,
}

struct Current {
    stream_id: Option<String>,
    previous: Option<String>,
    parts: BoxStream<'static, Part>,
    pending: Slot,
    /// From response.created, to report an interrupted response.
    response: Value,
    sequence: i64,
    done: Vec<Value>,
    open: BTreeMap<u64, String>,
    ended: bool,
}

enum Part {
    Event(Event),
    /// The upstream's error in Responses format.
    Refused(u16, Bytes),
    Failed(Error),
}

impl Current {
    fn id(&self) -> Option<&str> {
        self.response["id"].as_str()
    }

    fn next_sequence(&mut self) -> i64 {
        self.sequence += 1;
        self.sequence
    }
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
            if self.current.is_none()
                && let Some(create) = self.queue.pop_front()
            {
                self.start(create).await;
                continue;
            }
            let running = self.current.is_some();
            let part = async {
                match &mut self.current {
                    Some(current) => current.parts.next().await,
                    None => None,
                }
            };
            // Read on while a response is running, or it could not be interrupted.
            tokio::select! {
                frame = self.input.recv() => match frame {
                    Some(Frame::Data(message)) => self.receive(message).await,
                    Some(close) => {
                        self.ready.push_back(close);
                        self.closed = true;
                    }
                    None => self.closed = true,
                },
                part = part, if running => self.deliver(part).await,
            }
            if self.closed {
                self.current = None;
            }
        }
    }

    fn emit(&mut self, stream_id: Option<&str>, mut event: Value) {
        if let Some(id) = stream_id {
            event["stream_id"] = id.into();
        }
        let text = Message::Text(event.to_string());
        self.ready.push_back(Frame::Data(text));
    }

    fn refuse(&mut self, stream_id: Option<&str>, status: u16, error: Value) {
        let event = json!({ "type": "error", "status": status, "error": error });
        self.emit(stream_id, event);
    }

    fn reject(&mut self, stream_id: Option<&str>, error: &Error) {
        let (status, kind, code, message) = describe(error);
        let detail = json!({ "type": kind, "code": code, "message": message });
        self.refuse(stream_id, status, detail);
    }

    fn invalid(&mut self, stream_id: Option<&str>, message: &str) {
        let detail = json!({ "type": "invalid_request_error", "message": message });
        self.refuse(stream_id, 400, detail);
    }

    async fn receive(&mut self, message: Message) {
        let bytes = match &message {
            Message::Text(text) => text.as_bytes(),
            Message::Binary(bytes) => bytes,
        };
        let Ok(mut fields) = serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(bytes)
        else {
            return self.invalid(None, "not a valid event");
        };
        let mut text = |name: &str| {
            let field = fields.remove(name)?;
            serde_json::from_str::<Option<String>>(field.get()).ok()?
        };
        let kind = text("type").unwrap_or_default();
        let stream_id = text("stream_id");
        match kind.as_str() {
            "response.create" => {
                let previous = text("previous_response_id");
                let model = text("model").or_else(|| self.route.model.clone());
                let generate = fields.remove("generate");
                fields.remove("event_id");
                let create = Create {
                    stream_id,
                    previous,
                    model,
                    generate: generate.is_none_or(|v| v.get() != "false"),
                    fields,
                };
                if self.queue.len() == QUEUE {
                    let id = create.stream_id.as_deref();
                    self.reject(id, &Error::Limit);
                } else {
                    self.queue.push_back(create);
                }
            }
            "response.interrupt" => {
                let id = text("response_id").unwrap_or_default();
                self.interrupt(stream_id.as_deref(), &id).await;
            }
            _ => {
                let reason = format!("{kind} is not supported by the selected upstream");
                self.invalid(stream_id.as_deref(), &reason);
            }
        }
    }

    async fn start(&mut self, create: Create) {
        // Between two responses the connection can move to a new configuration.
        if let Some(manager) = &self.manager {
            self.session.runtime = manager.snapshot().runtime.clone();
        }
        let Create {
            stream_id,
            previous,
            model,
            generate,
            mut fields,
        } = create;
        let mut set = |name: &str, value: Value| {
            if let Ok(value) = to_raw_value(&value) {
                fields.insert(name.into(), value);
            }
        };
        if let Some(model) = &model {
            set("model", model.as_str().into());
        }
        if let Some(id) = &previous {
            set("previous_response_id", id.as_str().into());
        }
        set("stream", true.into());
        let body: Bytes = match serde_json::to_vec(&fields) {
            Ok(body) => body.into(),
            Err(_) => return self.invalid(stream_id.as_deref(), "not a valid event"),
        };
        let route = Route {
            model,
            resources: Vec::new(),
            ..self.route.clone()
        };
        if !generate {
            let session = self.session.clone();
            let local = self.local.clone();
            match warm(&session, local, &route, previous.as_deref(), &body).await {
                Ok(response) => {
                    let events = [("response.created", 0), ("response.completed", 1)];
                    for (kind, sequence) in events {
                        let mut response = response.clone();
                        if sequence == 0 {
                            response["status"] = "in_progress".into();
                        }
                        let event = json!({
                            "type": kind,
                            "sequence_number": sequence,
                            "response": response,
                        });
                        self.emit(stream_id.as_deref(), event);
                    }
                }
                Err(error) => self.reject(stream_id.as_deref(), &error),
            }
            return;
        }
        let request = Request {
            method: Method::POST,
            path: "/v1/responses".into(),
            query: None,
            headers: self.headers.clone(),
            body: Body::Complete(body),
        };
        let pending = Slot::default();
        let kept = (self.local.clone(), pending.clone());
        let session = self.session.clone();
        let limit = session.runtime.config.document_limit;
        let reply = async move {
            let deadline = session.begin()?;
            let call = Call { route, request };
            session.http(call, deadline.into_std(), Some(kept)).await
        };
        let parts = stream::once(reply).flat_map(move |reply| parts(reply, limit));
        self.current = Some(Current {
            stream_id,
            previous,
            parts: parts.boxed(),
            pending,
            response: Value::Null,
            sequence: 0,
            done: Vec::new(),
            open: BTreeMap::new(),
            ended: false,
        });
    }

    async fn deliver(&mut self, part: Option<Part>) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        let stream_id = current.stream_id.clone();
        let stream_id = stream_id.as_deref();
        match part {
            Some(Part::Event(event)) => {
                if event.data == "[DONE]" {
                    self.current = Some(current);
                    return;
                }
                current.observe(&event);
                if current.ended {
                    // Reading through HTTP EOF closes the meter and releases
                    // the leases. The client can stop polling after this frame.
                    let idle = self.session.runtime.config.stream_idle;
                    let tail =
                        async { while let Some(Part::Event(_)) = current.parts.next().await {} };
                    let _ = tokio::time::timeout(idle, tail).await;
                } else {
                    self.current = Some(current);
                }
                if let (None, Ok(text)) = (stream_id, std::str::from_utf8(&event.data)) {
                    self.ready
                        .push_back(Frame::Data(Message::Text(text.to_owned())));
                } else {
                    match serde_json::from_slice::<Value>(&event.data) {
                        Ok(event) => self.emit(stream_id, event),
                        Err(_) => self.reject(stream_id, &Error::Unavailable),
                    }
                }
            }
            Some(Part::Refused(status, body)) => {
                self.forget(&current);
                let error = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|mut body| Some(body.get_mut("error")?.take()))
                    .unwrap_or_else(
                        || json!({ "type": "server_error", "message": "upstream request failed" }),
                    );
                self.refuse(stream_id, status, error);
            }
            Some(Part::Failed(error)) => {
                self.forget(&current);
                // The client then sends its whole input, without the reference.
                let error = match error {
                    Error::Resource(resource::Error::NotFound) if current.previous.is_some() => {
                        Error::State(StateError::Missing)
                    }
                    error => error,
                };
                self.reject(stream_id, &error);
            }
            None => {
                let detail = json!({
                    "type": "server_error",
                    "message": "the upstream ended the response early",
                });
                self.refuse(stream_id, 502, detail);
            }
        }
    }

    /// A failed continuation has to be sent again with its whole input.
    fn forget(&self, current: &Current) {
        if let Some(id) = &current.previous {
            self.local.forget(id);
        }
    }

    /// Finished items stay valid, and what was generated so far is billed.
    async fn interrupt(&mut self, stream_id: Option<&str>, id: &str) {
        let current = self.current.take_if(|current| current.id() == Some(id));
        let Some(mut current) = current else {
            return self.invalid(stream_id, "the response is not in progress");
        };
        // Cancels the upstream request.
        current.parts = stream::empty().boxed();
        let stream_id = current.stream_id.clone();
        let stream_id = stream_id.as_deref();
        let sequence = current.next_sequence();
        self.emit(
            stream_id,
            json!({
                "type": "response.interrupt.accepted",
                "response_id": id,
                "sequence_number": sequence,
            }),
        );
        for (index, item) in std::mem::take(&mut current.open) {
            let sequence = current.next_sequence();
            self.emit(
                stream_id,
                json!({
                    "type": "response.output_item.interrupted",
                    "response_id": id,
                    "item_id": item,
                    "output_index": index,
                    "sequence_number": sequence,
                }),
            );
        }
        let sequence = current.next_sequence();
        let mut response = current.response;
        response["status"] = "incomplete".into();
        response["incomplete_details"] = json!({ "reason": "interrupted" });
        response["output"] = current.done.into();
        let mut event = json!({
            "type": "response.incomplete",
            "sequence_number": sequence,
            "response": response,
        });
        if let Some(pending) = take(&current.pending) {
            let response = event["response"].to_string();
            if let Err(error) = pending.commit(response.as_bytes()).await {
                tracing::error!(%error, "interrupted response not stored");
                fail(&mut event);
            }
        }
        self.emit(stream_id, event);
    }
}

/// Keep the input for the next request without asking an upstream.
async fn warm(
    session: &Session,
    local: Local,
    route: &Route,
    previous: Option<&str>,
    body: &Bytes,
) -> Result<Value, Error> {
    let deadline = session.begin()?;
    let verified = tokio::time::timeout_at(deadline, session.check_local(route))
        .await
        .map_err(|_| Error::Limit)??;
    let archive = session.archive(&verified, Some(local));
    let held = crate::engine::routing::references(body)?;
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
    let thread = Thread::open(archive, previous, false, true, Slot::default()).await?;
    if let Some(id) = previous
        && thread.pinned()
    {
        if crate::engine::routing::bound(
            &*session.runtime.cache,
            &verified.caller.identity,
            &crate::Resource::Response(id.to_owned()),
        )
        .await?
        .is_none()
        {
            return Err(Error::State(StateError::Missing));
        }
        return Err(crate::api::invalid(
            "previous_response_id",
            "only its upstream can continue this response",
        ));
    }
    let created_at = super::now_ms() / 1000;
    let response = json!({
        "id": response_id(),
        "object": "response",
        "created_at": created_at,
        "completed_at": created_at,
        "status": "completed",
        "model": route.model,
        "previous_response_id": previous,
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
    thread.warm(body, response.to_string().as_bytes()).await?;
    Ok(response)
}

fn parts(reply: Result<Reply, Error>, limit: usize) -> BoxStream<'static, Part> {
    let response = match reply {
        Ok(reply) => reply.response,
        Err(error) => return stream::once(async { Part::Failed(error) }).boxed(),
    };
    let status = response.status;
    if status.is_success() && upstream::format(&response.headers) == Format::Sse {
        let events = events(response.body, limit);
        return events
            .map(|event| match event {
                Ok(event) => Part::Event(event),
                Err(error) => Part::Failed(Error::Upstream(crate::channel::Failure::Transport(
                    error.to_string(),
                ))),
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
            Ok(body) => Part::Refused(status.as_u16(), body),
            Err(_) => Part::Refused(status.as_u16().max(400), Bytes::new()),
        }
    })
    .boxed()
}

impl Current {
    /// Deltas are forwarded unread.
    fn observe(&mut self, event: &Event) {
        #[derive(serde::Deserialize)]
        struct Fields {
            sequence_number: Option<i64>,
            output_index: Option<u64>,
            item: Option<Value>,
            response: Option<Value>,
        }
        let kind = event_type(event).unwrap_or_default();
        if kind.ends_with(".delta") {
            self.sequence += 1;
            return;
        }
        let Ok(fields) = serde_json::from_slice::<Fields>(&event.data) else {
            return;
        };
        self.sequence = fields.sequence_number.unwrap_or(self.sequence + 1);
        match (kind.as_str(), fields.output_index, fields.item) {
            ("response.output_item.added", Some(index), Some(item)) => {
                if let Some(id) = item["id"].as_str() {
                    self.open.insert(index, id.to_owned());
                }
            }
            ("response.output_item.done", Some(index), Some(item)) => {
                self.open.remove(&index);
                self.done.push(item);
            }
            ("response.created", ..) => self.response = fields.response.unwrap_or_default(),
            ("response.completed" | "response.incomplete" | "response.failed" | "error", ..) => {
                self.ended = true
            }
            _ => {}
        }
    }
}
