//! What the lanes read from events, and the events of the gateway itself.
use super::Name;
use crate::{
    Error,
    engine::duplex::{Client, MAX_ISSUED, answers_control, describe, payload},
    transport::{Frame, Message},
};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::{
    borrow::Cow,
    collections::{BTreeSet, VecDeque},
    mem::take,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit},
    time::Instant,
};

const BUFFER: &str = "content_part_buffer.";
const REFERENCE: &str = "\"content_part_buffer_reference\"";
/// Of a buffer, after the last answer about it.
const LIFETIME: Duration = Duration::from_secs(5 * 60);
/// An upstream without buffers may never answer.
const ANSWER: Duration = Duration::from_secs(30);
/// Buffer events that wait for their answers.
const ASKED: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Create,
    /// About audio for a later request.
    Buffer,
    Control,
}

/// The part of a client event that decides where it goes.
pub(super) struct Event {
    pub kind: Kind,
    /// This request uses audio that was sent ahead.
    pub refers: bool,
    pub model: Option<String>,
    pub previous: Option<String>,
    /// The running response that a control event is about.
    pub response: Option<String>,
}

impl Event {
    pub fn new(client: Client<'_>, bytes: &[u8]) -> (Name, Self) {
        let kind = match &*client.kind {
            "response.create" => Kind::Create,
            kind if kind.starts_with(BUFFER) => Kind::Buffer,
            _ => Kind::Control,
        };
        let create = kind == Kind::Create;
        let refers =
            create && std::str::from_utf8(bytes).is_ok_and(|text| text.contains(REFERENCE));
        let (previous, response) = if create {
            (client.previous_response_id, None)
        } else {
            (None, client.response_id.or(client.previous_response_id))
        };
        let event = Self {
            kind,
            refers,
            model: client.model.filter(|model| !model.is_empty()),
            previous,
            response,
        };
        (client.stream_id, event)
    }
}

/// Such a name needs no escapes in JSON.
pub(super) fn is_name(name: &str) -> bool {
    let valid = |b: u8| b.is_ascii_alphanumeric() || b"_.-".contains(&b);
    matches!(name.len(), 1..=256) && name.bytes().all(valid)
}

#[derive(Deserialize)]
struct Server<'a> {
    #[serde(rename = "type", borrow, default)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    stream_id: Option<&'a RawValue>,
    response: Option<Response>,
    buffer_id: Option<String>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Named {
    buffer_id: Option<String>,
}

#[derive(Deserialize)]
struct Failed {
    details: Option<Named>,
}

#[derive(Deserialize)]
struct Response {
    id: Option<String>,
}

enum Change {
    Started(String),
    Ended(Option<String>),
    /// With the buffer that the error is about.
    Refused(Option<String>),
    Answered,
    Buffered(String),
    Deleted(String),
    None,
}

impl Server<'_> {
    fn change(&mut self) -> Change {
        let mut id = || self.response.take().and_then(|response| response.id);
        match &*self.kind {
            "response.created" | "response.queued" | "response.in_progress" => {
                id().map_or(Change::None, Change::Started)
            }
            "response.completed"
            | "response.incomplete"
            | "response.failed"
            | "response.cancelled" => Change::Ended(id()),
            "error" => {
                let error = self.error.and_then(|e| serde_json::from_str(e.get()).ok());
                Change::Refused(error.and_then(|e: Failed| e.details?.buffer_id))
            }
            kind if kind.starts_with(BUFFER) => {
                let id = self.buffer_id.take().unwrap_or_default();
                match kind.ends_with(".deleted") {
                    true => Change::Deleted(id),
                    false => Change::Buffered(id),
                }
            }
            kind if answers_control(kind) => Change::Answered,
            _ => Change::None,
        }
    }
}

/// The upstream connection of one lane, as its events describe it.
pub(super) struct State {
    inner: Mutex<Inner>,
    /// The upstream connection has ended.
    pub ended: Notify,
}

struct Inner {
    /// An event is being handled.
    working: bool,
    alive: bool,
    /// Requests without a response so far.
    waiting: usize,
    /// Other events without an answer so far.
    controls: usize,
    active: Vec<String>,
    issued: VecDeque<String>,
    /// Audio that only this upstream connection has.
    buffers: Vec<Buffer>,
    /// Buffer events without an answer so far, by their buffer.
    asked: VecDeque<(String, Instant)>,
    /// For audio of the gateway in requests that are not over.
    audio: Vec<OwnedSemaphorePermit>,
    used: Instant,
}

struct Buffer {
    id: String,
    until: Instant,
    /// By a request without a response so far.
    taken: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                working: false,
                alive: false,
                waiting: 0,
                controls: 0,
                active: Vec::new(),
                issued: VecDeque::new(),
                buffers: Vec::new(),
                asked: VecDeque::new(),
                audio: Vec::new(),
                used: Instant::now(),
            }),
            ended: Notify::new(),
        }
    }
}

impl Inner {
    fn is_running(&self) -> bool {
        self.waiting > 0 || !self.active.is_empty()
    }

    fn started(&mut self, id: String) {
        if self.active.contains(&id) {
            return;
        }
        // The upstream can also continue a response by itself.
        self.waiting = self.waiting.saturating_sub(1);
        self.buffers.retain(|buffer| !buffer.taken);
        self.issue(&id);
        self.active.push(id);
    }

    fn issue(&mut self, id: &str) {
        if self.issued.back().is_none_or(|last| last != id) {
            self.issued.push_back(id.to_owned());
            if self.issued.len() > MAX_ISSUED {
                self.issued.pop_front();
            }
        }
    }

    fn ended(&mut self, id: Option<String>) {
        let known = |active: &String| id.as_ref() == Some(active);
        if let Some(i) = self.active.iter().position(known) {
            self.active.remove(i);
        } else {
            self.waiting = self.waiting.saturating_sub(1);
            if let Some(id) = &id {
                self.issue(id);
            }
        }
    }

    /// An error answers a request or another event, or else it ends the
    /// running response.
    fn refused(&mut self, buffer: Option<String>) {
        if buffer.is_some_and(|id| self.answered(&id)) {
            return;
        }
        if self.waiting > 0 {
            self.waiting -= 1;
            if self.waiting == 0 {
                self.buffers
                    .iter_mut()
                    .for_each(|buffer| buffer.taken = false);
            }
        } else if self.controls > 0 {
            self.controls -= 1;
        } else if self.asked.pop_front().is_none() {
            self.active.clear();
        }
    }

    /// Whether an event about this buffer has waited for an answer.
    fn answered(&mut self, id: &str) -> bool {
        let asked = self.asked.iter().position(|(asked, _)| asked == id);
        asked.and_then(|i| self.asked.remove(i)).is_some()
    }

    fn buffered(&mut self, id: String, live: bool) {
        self.answered(&id);
        let now = Instant::now();
        self.buffers.retain(|b| b.id != id && b.until > now);
        if live {
            self.buffers.push(Buffer {
                id,
                until: now + LIFETIME,
                taken: false,
            });
        }
    }
}

impl State {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn work(&self, working: bool) {
        let mut inner = self.lock();
        inner.working = working;
        inner.used = Instant::now();
    }

    /// Before an event is sent, since the answer can be faster.
    pub fn sent(&self, event: &Event, bytes: &[u8], audio: Vec<OwnedSemaphorePermit>) {
        let mut inner = self.lock();
        match event.kind {
            Kind::Create => {
                inner.waiting += 1;
                inner.audio.extend(audio);
                if event.refers && !inner.buffers.is_empty() {
                    let text = std::str::from_utf8(bytes).unwrap_or_default();
                    for buffer in &mut inner.buffers {
                        buffer.taken |= text.contains(&json!(buffer.id).to_string());
                    }
                }
            }
            Kind::Buffer => {
                let named = serde_json::from_slice(bytes).ok();
                let id = named.and_then(|named: Named| named.buffer_id);
                let asked = (id.unwrap_or_default(), Instant::now());
                inner.asked.push_back(asked);
            }
            Kind::Control => inner.controls += 1,
        }
    }

    /// Whether audio would be lost with the upstream connection.
    pub fn has_buffers(&self) -> bool {
        let inner = self.lock();
        let now = Instant::now();
        let asked = inner.asked.back();
        asked.is_some_and(|(_, at)| *at + ANSWER > now)
            || inner.buffers.iter().any(|buffer| buffer.until > now)
    }

    pub fn takes_buffers(&self) -> bool {
        self.lock().asked.len() < ASKED
    }

    pub fn connected(&self) {
        let mut inner = self.lock();
        inner.disconnect();
        inner.alive = true;
    }

    /// Returns how many responses will not get their end any more, and how many
    /// buffer events no answer.
    pub fn disconnected(&self) -> usize {
        self.ended.notify_one();
        self.lock().disconnect()
    }

    pub fn is_alive(&self) -> bool {
        self.lock().alive
    }

    pub fn is_running(&self) -> bool {
        self.lock().is_running()
    }

    pub fn is_busy(&self) -> bool {
        let inner = self.lock();
        inner.working || inner.is_running()
    }

    pub fn idle_for(&self) -> Duration {
        self.lock().used.elapsed()
    }

    pub fn issued(&self, id: &str) -> bool {
        self.lock().issued.iter().rev().any(|known| known == id)
    }

    /// Follow an upstream event, and add the stream ID if it is missing.
    pub fn observe(&self, frame: Frame, name: Option<&str>) -> Frame {
        let Some(mut event) = read(&frame) else {
            return frame;
        };
        match event.change() {
            Change::None => {}
            change => {
                let mut inner = self.lock();
                inner.used = Instant::now();
                match change {
                    Change::Started(id) => inner.started(id),
                    Change::Ended(id) => inner.ended(id),
                    Change::Refused(buffer) => inner.refused(buffer),
                    Change::Answered => inner.controls = inner.controls.saturating_sub(1),
                    Change::Buffered(id) => inner.buffered(id, true),
                    Change::Deleted(id) => inner.buffered(id, false),
                    Change::None => {}
                }
                if !inner.is_running() {
                    inner.audio.clear();
                }
            }
        }
        let Some(name) = name else {
            return frame;
        };
        let given = event.stream_id.map(RawValue::get);
        let same = given
            .and_then(|given| given.strip_prefix('"')?.strip_suffix('"'))
            .is_some_and(|given| given == name);
        let empty = event.kind.is_empty();
        match given {
            _ if same || empty => frame,
            _ => with_stream(frame, name),
        }
    }
}

impl Inner {
    fn disconnect(&mut self) -> usize {
        let unfinished = self.waiting + self.active.len() + take(&mut self.asked).len();
        (self.alive, self.waiting, self.controls) = (false, 0, 0);
        self.active.clear();
        self.issued.clear();
        self.buffers.clear();
        self.audio.clear();
        unfinished
    }
}

fn read(frame: &Frame) -> Option<Server<'_>> {
    serde_json::from_slice(payload(frame)?).ok()
}

/// Name the stream of an event that has another one or none.
pub(super) fn with_stream(frame: Frame, name: &str) -> Frame {
    let named = payload(&frame).and_then(|bytes| {
        let text = std::str::from_utf8(bytes).ok()?;
        if text.contains("\"stream_id\"") {
            let mut event: Value = serde_json::from_str(text).ok()?;
            event["stream_id"] = name.into();
            return Some(event.to_string());
        }
        let fields = text.trim_start().strip_prefix('{')?;
        Some(format!("{{\"stream_id\":\"{name}\",{fields}"))
    });
    match (named, &frame) {
        (Some(text), Frame::Data(Message::Binary(_))) => Frame::Data(Message::Binary(text.into())),
        (Some(text), _) => Frame::Data(Message::Text(text)),
        (None, _) => frame,
    }
}

/// Responses of the bridge, by the lane that asked for them.
#[derive(Default)]
pub(super) struct Bridged {
    issued: VecDeque<(Name, String)>,
}

impl Bridged {
    pub fn observe(&mut self, frame: &Frame) {
        let Some(mut event) = read(frame) else {
            return;
        };
        let (Change::Started(id) | Change::Ended(Some(id))) = event.change() else {
            return;
        };
        let name = event.stream_id.map(RawValue::get);
        let name: Name = name.and_then(|name| serde_json::from_str(name).ok());
        let issued = (name, id);
        if !self.issued.iter().rev().any(|known| *known == issued) {
            self.issued.push_back(issued);
            if self.issued.len() > MAX_ISSUED {
                self.issued.pop_front();
            }
        }
    }

    pub fn issued(&self, id: &str) -> bool {
        self.issued.iter().rev().any(|(_, known)| known == id)
    }

    pub fn lanes(&self, id: &str) -> BTreeSet<Name> {
        let issued = self.issued.iter().filter(|(_, known)| known == id);
        issued.map(|(lane, _)| lane.clone()).collect()
    }
}

pub(super) fn refusal(name: Option<&str>, error: &Error) -> Frame {
    let (status, kind, code, message) = describe(error);
    failure(name, status, kind, code, &message)
}

pub(super) fn failure(
    name: Option<&str>,
    status: u16,
    kind: &str,
    code: &str,
    message: &str,
) -> Frame {
    let error = json!({ "type": kind, "code": code, "message": message });
    event(
        json!({ "type": "error", "status": status, "error": error }),
        name,
    )
}

fn event(mut event: Value, name: Option<&str>) -> Frame {
    if let Some(name) = name {
        event["stream_id"] = name.into();
    }
    Frame::Data(Message::Text(event.to_string()))
}

/// Refuse a control event for a response that the lane does not have.
pub(super) fn unknown_response(frame: &Frame, name: Option<&str>) -> Frame {
    const CODE: &str = "response_not_found";
    const MESSAGE: &str = "the response does not belong to this stream";
    const KIND: &str = "invalid_request_error";
    let sent = payload(frame).and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
    let mut sent = sent.unwrap_or_default();
    let refused = match sent["type"].as_str() {
        Some("response.steer") => json!({
            "type": "response.steer.failed",
            "sequence_number": 0,
            "steer": {
                "previous_response_id": sent["previous_response_id"].take(),
                "input": sent["input"].take(),
            },
            "error": { "type": KIND, "code": CODE, "message": MESSAGE },
        }),
        Some("response.inject") => json!({
            "type": "response.inject.failed",
            "sequence_number": 0,
            "response_id": sent["response_id"].take(),
            "input": sent["input"].take(),
            "error": { "code": CODE, "message": MESSAGE },
        }),
        _ => return failure(name, 400, KIND, CODE, MESSAGE),
    };
    event(refused, name)
}
