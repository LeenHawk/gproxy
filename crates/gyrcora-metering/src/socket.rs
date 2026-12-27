//! Reports belong to a response, a transcription, a Live turn or the session
//! clock. No frame payload is retained. The host supplies connection identity.
use crate::{
    Meter,
    Metric::*,
    Observe, RequestFacts, Usage,
    generation::{OpenAiUsage, ToolUsage, wire_name},
    tools::Item,
};
use gyrcora_protocol::{
    Dialect, Operation, OperationKind, Transport, gemini::live::LiveUsageMetadata,
};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum SocketUnit {
    Response {
        id: Option<String>,
        stream_id: Option<String>,
    },
    Transcription {
        item_id: String,
        content_index: i64,
    },
    Decision {
        id: String,
    },
    Turn {
        ordinal: u64,
    },
    Session {
        id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketUsage {
    pub unit: SocketUnit,
    pub usage: Usage,
}

#[derive(Default)]
struct Requests {
    model: Option<String>,
    pending: HashMap<Option<String>, VecDeque<RequestFacts>>,
}

/// Only the outgoing half needs this handle. Lock on setup or turn creation,
/// never while waiting for transport I/O or reporting usage.
#[derive(Clone)]
pub struct SocketRequests {
    shared: Arc<Mutex<Requests>>,
}

impl SocketRequests {
    pub fn observe(&self, bytes: &[u8]) {
        if let Ok(e) = serde_json::from_slice(bytes) {
            self.client(e);
        }
    }

    pub fn json(&self, value: &Value) {
        if let Ok(e) = Client::deserialize(value) {
            self.client(e);
        }
    }

    fn client(&self, e: Client<'_>) {
        if e.kind == Some("response.create") && e.generate != Some(false) {
            let facts = RequestFacts {
                model: e.model,
                service_tier: e.service_tier,
                ..Default::default()
            };
            self.shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending
                .entry(e.stream_id)
                .or_default()
                .push_back(facts);
        } else if let Some(model) = e.setup.or(e.session).and_then(|s| s.model) {
            self.shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .model = Some(model);
        }
    }

    fn next(&self, stream: &Option<String>) -> Option<RequestFacts> {
        let mut requests = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        let queue = requests.pending.get_mut(stream)?;
        let mut facts = queue.pop_front()?;
        if queue.is_empty() {
            requests.pending.remove(stream);
        }
        if facts.model.is_none() {
            facts.model.clone_from(&requests.model);
        }
        Some(facts)
    }

    fn session(&self) -> RequestFacts {
        RequestFacts {
            model: self
                .shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .model
                .clone(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct Client<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    stream_id: Option<String>,
    generate: Option<bool>,
    model: Option<String>,
    service_tier: Option<String>,
    setup: Option<Session>,
    session: Option<Session>,
}

#[derive(Deserialize)]
struct Session {
    id: Option<String>,
    model: Option<String>,
}

struct Active {
    stream: Option<String>,
    meter: Meter,
}

pub struct SocketMeter {
    operation: Operation,
    requests: SocketRequests,
    active: HashMap<String, Active>,
    seen: HashSet<Identity>,
    live: Option<Meter>,
    session_id: Option<String>,
    session_model: Option<String>,
    ordinal: u64,
    closed: bool,
}

const ITEM_DONE: &str = "response.output_item.done";

#[derive(PartialEq, Eq, Hash)]
enum Identity {
    Response(String),
    Transcription(String, i64),
    Decision(String),
}

impl SocketMeter {
    pub fn new(operation: Operation) -> Option<Self> {
        if operation.transport() != Transport::WebSocket {
            return None;
        }
        Some(Self {
            operation,
            requests: SocketRequests {
                shared: Arc::default(),
            },
            active: HashMap::new(),
            seen: HashSet::new(),
            live: None,
            session_id: None,
            session_model: None,
            ordinal: 0,
            closed: false,
        })
    }

    pub fn requests(&self) -> SocketRequests {
        self.requests.clone()
    }

    /// A server message, not a transport fragment. Transport errors are handled at finish.
    pub fn observe(&mut self, bytes: &[u8]) -> Option<SocketUsage> {
        if self.operation.dialect() == Dialect::Gemini {
            return self.gemini(serde_json::from_slice(bytes).ok()?);
        }
        self.openai(serde_json::from_slice(bytes).ok()?)
    }

    pub fn json(&mut self, value: &Value) -> Option<SocketUsage> {
        if self.operation.dialect() == Dialect::Gemini {
            return self.gemini(Gemini::deserialize(value).ok()?);
        }
        self.openai(Event::deserialize(value).ok()?)
    }

    /// Some upstreams use the ID of an ended response again. Only a new
    /// response begins with `response.created`, a late event does not.
    fn renew(&mut self, id: &str) {
        self.seen.remove(&Identity::Response(id.to_owned()));
        // An earlier one can have ended with nothing but an error event.
        self.active.remove(id);
    }

    fn openai(&mut self, e: Event<'_>) -> Option<SocketUsage> {
        match self.operation.kind() {
            OperationKind::GenerateContent | OperationKind::ConnectRealtime => match e.kind {
                "session.created" | "session.updated" => {
                    if let Some(model) = e.session.and_then(|s| s.model) {
                        self.session_model = Some(model);
                    }
                    None
                }
                "conversation.item.input_audio_transcription.completed" => self.transcription(e),
                "error" => {
                    let facts = self.requests.next(&e.stream_id)?;
                    let mut meter = Meter::empty(self.operation);
                    meter.request(facts);
                    Some(SocketUsage {
                        unit: SocketUnit::Response {
                            id: None,
                            stream_id: e.stream_id,
                        },
                        usage: meter.finish(),
                    })
                }
                ITEM_DONE => self.item(e.response_id, &e.stream_id, e.item?),
                _ => self.response(e.kind, e.stream_id, e.response?),
            },
            _ => self.openai_live(e),
        }
    }

    fn item(
        &mut self,
        response: Option<String>,
        stream: &Option<String>,
        item: Item,
    ) -> Option<SocketUsage> {
        let active = match response {
            Some(id) => self.active.get_mut(&id),
            None => self.active.values_mut().find(|a| a.stream == *stream),
        };
        active?.meter.item(item);
        None
    }

    fn response(&mut self, kind: &str, stream: Option<String>, r: Reply) -> Option<SocketUsage> {
        let terminal = matches!(
            kind,
            "response.completed"
                | "response.done"
                | "response.failed"
                | "response.incomplete"
                | "response.cancelled"
        );
        if !terminal
            && !matches!(
                kind,
                "response.created" | "response.in_progress" | "response.queued"
            )
        {
            return None;
        }
        let id = r.id;
        if !terminal && id.is_none() {
            return None;
        }
        if let Some(id) = &id {
            if kind == "response.created" {
                self.renew(id);
            }
            let key = Identity::Response(id.clone());
            if self.seen.contains(&key) {
                return None;
            }
            if terminal {
                self.seen.insert(key);
            }
        }
        let mut active = id
            .as_ref()
            .and_then(|id| self.active.remove(id))
            .unwrap_or_else(|| {
                let mut meter = Meter::empty(self.operation);
                meter.request(
                    self.requests
                        .next(&stream)
                        .unwrap_or_else(|| self.requests.session()),
                );
                Active { stream, meter }
            });
        let m = &mut active.meter;
        if let Some(model) = r.model.as_deref() {
            m.model(Some(model));
        } else if m.usage.response_model.is_none() {
            m.model(self.session_model.as_deref());
        }
        if let Some(tier) = r.service_tier {
            m.usage.actual_service_tier = Some(tier);
        }
        if let Some(u) = r.usage {
            u.observe(m);
            if let Some(t) = r.tool_usage {
                t.observe(m);
            }
        } else if terminal && !m.usage.quantities.is_empty() {
            m.incomplete();
        }
        m.items(r.output.unwrap_or_default());
        if !terminal {
            self.active.insert(id?, active);
            return None;
        }
        if !matches!(kind, "response.completed" | "response.done")
            || r.status
                .as_deref()
                .is_some_and(|s| matches!(s, "failed" | "cancelled" | "incomplete"))
        {
            m.incomplete();
        }
        Some(SocketUsage {
            unit: SocketUnit::Response {
                id,
                stream_id: active.stream,
            },
            usage: active.meter.finish(),
        })
    }

    fn transcription(&mut self, e: Event<'_>) -> Option<SocketUsage> {
        let (item_id, content_index) = (e.item_id?.to_owned(), e.content_index?);
        let u = e.usage?;
        if !self
            .seen
            .insert(Identity::Transcription(item_id.clone(), content_index))
        {
            return None;
        }
        let mut m = Meter::empty(self.operation);
        m.set(InputTokens, u.input_tokens);
        m.set(OutputTokens, u.output_tokens);
        m.set(
            AudioInputTokens,
            u.input_token_details.and_then(|d| d.audio_tokens),
        );
        if let Some(seconds) = u.seconds {
            m.audio_duration(&seconds);
        }
        Some(SocketUsage {
            unit: SocketUnit::Transcription {
                item_id,
                content_index,
            },
            usage: m.finish(),
        })
    }

    fn openai_live(&mut self, e: Event<'_>) -> Option<SocketUsage> {
        match e.kind {
            "response.event" => {
                let event = e.event?;
                if event.kind == ITEM_DONE {
                    return self.item(event.response_id, &e.stream_id, event.item?);
                }
                self.response(event.kind, e.stream_id, event.response?)
            }
            "decision.event" => {
                let event = e.event?;
                if event.kind != "decision.completed" {
                    return None;
                }
                let r = event.decision?;
                let id = r.id.or_else(|| e.event_id.map(str::to_owned))?;
                if !self.seen.insert(Identity::Decision(id.clone())) {
                    return None;
                }
                let mut m = Meter::empty(self.operation);
                m.usage.response_model = r.model;
                if let Some(u) = r.usage {
                    u.observe(&mut m);
                }
                Some(SocketUsage {
                    unit: SocketUnit::Decision { id },
                    usage: m.finish(),
                })
            }
            "session.created"
            | "session.started"
            | "session.updated"
            | "session.usage.updated"
            | "session.closed"
                if !self.closed =>
            {
                if let Some(id) = e.session_id.or_else(|| e.session.as_ref()?.id.clone()) {
                    self.session_id = Some(id);
                }
                let meter = self
                    .live
                    .get_or_insert_with(|| Meter::empty(self.operation));
                meter.model(e.session.as_ref().and_then(|s| s.model.as_deref()));
                let seconds = e.usage.and_then(|u| u.seconds);
                if let Some(seconds) = &seconds {
                    meter.duration(LiveMilliseconds, seconds);
                }
                if e.kind != "session.closed" {
                    return None;
                }
                self.closed = true;
                self.end_live(seconds.is_none())
            }
            _ => None,
        }
    }

    fn gemini(&mut self, e: Gemini) -> Option<SocketUsage> {
        let content = e.server_content.unwrap_or_default();
        if content.model_turn.is_some() {
            self.live
                .get_or_insert_with(|| Meter::empty(self.operation));
        }
        if let Some(usage) = e.usage_metadata {
            usage.observe(
                self.live
                    .get_or_insert_with(|| Meter::empty(self.operation)),
            );
        }
        if content.turn_complete == Some(true) || content.interrupted == Some(true) {
            return self.end_live(content.interrupted == Some(true));
        }
        None
    }

    fn end_live(&mut self, partial: bool) -> Option<SocketUsage> {
        let mut meter = self.live.take()?;
        meter.request(self.requests.session());
        if partial {
            meter.incomplete();
        }
        let unit = if self.operation.dialect() == Dialect::Gemini {
            self.ordinal += 1;
            SocketUnit::Turn {
                ordinal: self.ordinal,
            }
        } else {
            SocketUnit::Session {
                id: self.session_id.take(),
            }
        };
        Some(SocketUsage {
            unit,
            usage: meter.finish(),
        })
    }

    /// Flush snapshots lacking a terminal event. Completed units are already emitted.
    pub fn finish(mut self, mut publish: impl FnMut(SocketUsage)) {
        if let Some(report) = self.end_live(true) {
            publish(report);
        }
        for (id, mut active) in self.active {
            active.meter.incomplete();
            publish(SocketUsage {
                unit: SocketUnit::Response {
                    id: Some(id),
                    stream_id: active.stream,
                },
                usage: active.meter.finish(),
            });
        }
        let pending = std::mem::take(
            &mut self
                .requests
                .shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending,
        );
        for (stream, requests) in pending {
            for request in requests {
                let mut meter = Meter::empty(self.operation);
                meter.request(request);
                publish(SocketUsage {
                    unit: SocketUnit::Response {
                        id: None,
                        stream_id: stream.clone(),
                    },
                    usage: meter.finish(),
                });
            }
        }
    }
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    stream_id: Option<String>,
    event_id: Option<&'a str>,
    session_id: Option<String>,
    session: Option<Session>,
    item_id: Option<&'a str>,
    content_index: Option<i64>,
    response_id: Option<String>,
    response: Option<Reply>,
    item: Option<Item>,
    usage: Option<UsageFields>,
    #[serde(borrow)]
    event: Option<Delegated<'a>>,
}

#[derive(Deserialize)]
struct Delegated<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    response_id: Option<String>,
    response: Option<Reply>,
    item: Option<Item>,
    decision: Option<Reply>,
}

#[derive(Deserialize)]
struct Reply {
    id: Option<String>,
    model: Option<String>,
    status: Option<String>,
    service_tier: Option<String>,
    usage: Option<OpenAiUsage>,
    tool_usage: Option<ToolUsage>,
    output: Option<Vec<Item>>,
}

#[derive(Deserialize)]
struct UsageFields {
    seconds: Option<Number>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    input_token_details: Option<AudioDetails>,
}
#[derive(Deserialize)]
struct AudioDetails {
    audio_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct Gemini {
    #[serde(alias = "usageMetadata")]
    usage_metadata: Option<LiveUsageMetadata>,
    #[serde(alias = "serverContent")]
    server_content: Option<ServerContent>,
}
#[derive(Default, Deserialize)]
struct ServerContent {
    #[serde(alias = "modelTurn")]
    model_turn: Option<serde::de::IgnoredAny>,
    #[serde(alias = "turnComplete")]
    turn_complete: Option<bool>,
    interrupted: Option<bool>,
}

impl Observe for LiveUsageMetadata {
    fn observe(&self, m: &mut Meter) {
        let output = match (self.response_token_count, self.thoughts_token_count) {
            (None, None) => None,
            (a, b) => a.unwrap_or_default().checked_add(b.unwrap_or_default()),
        };
        m.snapshot(
            self.prompt_token_count,
            self.cached_content_token_count,
            None,
            output,
        );
        m.set(ReasoningTokens, self.thoughts_token_count);
        m.set(ToolInputTokens, self.tool_use_prompt_token_count);
        m.modalities(self.prompt_tokens_details.as_deref(), true);
        m.cached_media(self.cache_tokens_details.as_deref());
        m.modalities(self.response_tokens_details.as_deref(), false);
        m.usage.actual_service_tier = wire_name(&self.service_tier);
    }
}
