//! An OpenAI Realtime client on a Gemini Live upstream.
//!
//! Gemini takes its configuration once, in the first frame. It is held back
//! until the client sends content, so that a client can configure the session
//! in several updates. `session.updated` confirms the configuration held here.
//! If the upstream refuses it, the client gets an error before the close.
//!
//! Gemini has one implicit turn instead of response objects. A response
//! begins with the first output, and ends with the turn, an interruption or a
//! tool call, after which Realtime clients expect to be able to answer.
mod client;
mod config;
mod response;
mod server;

use super::{Models, link::Output, pcm::Transcoder};
use crate::{ConversionError, family::id};
use config::Settings;
use gyrcora_protocol::{gemini::live::LiveUsageMetadata, transport::Close};
use response::Response;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    Held,
    Sent,
    Complete,
}

/// A user message made of audio. Its transcript can arrive at any time until
/// the next one begins.
struct Input {
    id: String,
    /// Position in the input signal, in samples.
    start: u64,
    /// The client was told that speech started.
    started: bool,
    committed: bool,
    transcript: String,
    transcribed: bool,
}

impl Input {
    fn new(start: u64) -> Self {
        Self {
            id: id("item_"),
            start,
            started: false,
            committed: false,
            transcript: String::new(),
            transcribed: false,
        }
    }
}

struct Call {
    name: String,
    /// Gemini issued it in this session and waits for the answer.
    native: bool,
}

pub(super) struct Session {
    models: Models,
    limit: usize,
    /// The session object as the client sees it.
    object: Value,
    settings: Settings,
    setup: Setup,

    uplink: Transcoder,
    /// Samples received from the client.
    clock: u64,
    input: Input,
    /// Between activityStart and activityEnd, without automatic detection.
    activity: bool,
    /// The client ended the audio stream, which makes Gemini answer.
    stream_ended: bool,

    last_item: Option<String>,
    calls: BTreeMap<String, Call>,
    /// Answers to native calls. They go out together, once a response is wanted.
    outputs: Vec<Value>,
    outputs_size: usize,

    /// The metadata of a response that the client wants and Gemini has not
    /// begun.
    requested: Option<Value>,
    response: Option<Response>,
    /// The client, not speech, stopped the current generation.
    stopped: bool,
    /// The end of an interrupted turn is still to come.
    tail: bool,
    usage: Option<LiveUsageMetadata>,
}

impl Session {
    pub fn new(models: Models, limit: usize) -> Self {
        let object = config::initial(models.shown());
        let settings = Settings::default();
        Self {
            uplink: settings.uplink(),
            models,
            limit,
            object,
            settings,
            setup: Setup::Held,
            clock: 0,
            input: Input::new(0),
            activity: false,
            stream_ended: false,
            last_item: None,
            calls: BTreeMap::new(),
            outputs: Vec::new(),
            outputs_size: 0,
            requested: None,
            response: None,
            stopped: false,
            tail: false,
            usage: None,
        }
    }

    /// Emit a server event. Every one has an ID of its own.
    fn emit(&self, out: &mut Output, kind: &str, mut event: Value) {
        event["type"] = kind.into();
        event["event_id"] = id("event_").into();
        out.reply(event);
    }

    fn fail(&self, out: &mut Output, code: &str, message: &str) {
        let error = json!({
            "type": "server_error", "code": code, "message": message, "param": null, "event_id": null,
        });
        self.emit(out, "error", json!({ "error": error }));
    }

    /// Send content. The first one is preceded by the setup.
    fn send(&mut self, out: &mut Output, event: Value) {
        if self.setup == Setup::Held {
            self.setup = Setup::Sent;
            let setup = self.settings.setup(&self.models.native);
            out.send(json!({ "setup": setup }));
        }
        match self.setup {
            Setup::Complete => out.send(event),
            _ => out.send_permitted(event),
        }
    }

    /// Append to the conversation, which makes Gemini stop talking.
    fn send_content(&mut self, out: &mut Output, content: Value) {
        self.stopped |= self.response.is_some();
        self.send(out, json!({ "clientContent": content }));
    }

    fn millis(&self, samples: u64) -> u64 {
        self.settings.input.millis(samples)
    }

    /// Announce an item that is complete as soon as it exists.
    fn add_item(&mut self, out: &mut Output, item: Value) {
        for kind in ["conversation.item.added", "conversation.item.done"] {
            let event = json!({ "previous_item_id": self.last_item, "item": item });
            self.emit(out, kind, event);
        }
        self.last_item = item["id"].as_str().map(str::to_owned);
    }

    fn commit_input(&mut self, out: &mut Output) {
        self.input.committed = true;
        let id = self.input.id.clone();
        let event = json!({ "previous_item_id": self.last_item, "item_id": id });
        self.emit(out, "input_audio_buffer.committed", event);
        let content = json!([{ "type": "input_audio", "transcript": null }]);
        let item = json!({
            "id": id, "object": "realtime.item", "type": "message", "status": "completed",
            "role": "user", "content": content,
        });
        self.add_item(out, item);
    }

    /// Everything from here on belongs to a new user message.
    fn next_input(&mut self, out: &mut Output) {
        self.finish_transcript(out);
        self.input = Input::new(self.clock);
    }

    fn finish_transcript(&mut self, out: &mut Output) {
        if self.input.transcribed || self.input.transcript.is_empty() {
            return;
        }
        self.input.transcribed = true;
        let samples = self.clock - self.input.start;
        let event = json!({
            "item_id": self.input.id,
            "content_index": 0,
            "transcript": std::mem::take(&mut self.input.transcript),
            // Gemini includes this in the usage of the turn.
            "usage": { "type": "duration", "seconds": self.millis(samples) as f64 / 1000.0 },
        });
        let kind = "conversation.item.input_audio_transcription.completed";
        self.emit(out, kind, event);
    }
}

impl super::link::Session for Session {
    fn open(&mut self, out: &mut Output) {
        let event = json!({ "session": self.object });
        self.emit(out, "session.created", event);
    }

    fn client(&mut self, event: &[u8], out: &mut Output) -> Result<(), ConversionError> {
        self.receive(event, out);
        Ok(())
    }

    fn server(&mut self, event: &[u8], out: &mut Output) -> Result<(), ConversionError> {
        self.deliver(event, out)
    }

    fn closing(&mut self, close: Option<&Close>, out: &mut Output) {
        if self.setup == Setup::Sent {
            let reason = close.map_or("", |close| &close.reason);
            let message = format!("the upstream did not accept the session: {reason}");
            self.fail(out, "session_failed", &message);
        }
    }

    fn permit(&mut self) -> bool {
        self.setup == Setup::Complete
    }
}
