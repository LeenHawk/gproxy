//! Events of the Realtime client.
//!
//! Items go to Gemini at once, without asking for an answer. Tool results wait
//! for `response.create`, because Gemini answers them by itself. Fixed losses:
//! a system item becomes user text, and an item added during a response stops
//! that response.
use super::{Call, Session, Setup, config};
use crate::{
    ConversionError,
    duplex::{
        link::{Output, parse},
        pcm::{Format, Transcoder, oversized},
    },
    family::{error, id},
};
use gyrcora_protocol::openai::realtime::{
    ConversationItem, ConversationItemCreateEvent, InputAudioBufferAppendEvent,
    RealtimeConversationItemUserMessageContentType as UserContent,
    RealtimeConversationMessage as Message, RealtimeResponseCreateParams, ResponseCancelEvent,
    ResponseCreateEvent,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Default, Deserialize)]
struct Head {
    #[serde(rename = "type", default)]
    kind: String,
    event_id: Option<String>,
}

/// One refused event. The session goes on.
struct Refusal {
    code: &'static str,
    field: Option<String>,
    message: String,
}

impl From<ConversionError> for Refusal {
    fn from(error: ConversionError) -> Self {
        Self {
            code: "invalid_value",
            field: Some(error.field),
            message: error.reason,
        }
    }
}

fn refuse(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        code,
        field: None,
        message: message.into(),
    }
}

type Result<T = ()> = std::result::Result<T, Refusal>;

impl Session {
    pub(super) fn receive(&mut self, event: &[u8], out: &mut Output) {
        let (head, result) = match parse::<Head>(event) {
            Ok(head) => {
                let result = self.dispatch(&head.kind, event, out);
                (head, result)
            }
            Err(error) => (Head::default(), Err(error.into())),
        };
        if let Err(refusal) = result {
            let error = json!({
                "type": "invalid_request_error",
                "code": refusal.code,
                "message": refusal.message,
                "param": refusal.field,
                "event_id": head.event_id,
            });
            self.emit(out, "error", json!({ "error": error }));
        }
    }

    fn dispatch(&mut self, kind: &str, event: &[u8], out: &mut Output) -> Result {
        match kind {
            "input_audio_buffer.append" => {
                let event: InputAudioBufferAppendEvent = parse(event)?;
                self.append_audio(event.audio, out)
            }
            "input_audio_buffer.commit" => self.commit_audio(out),
            "input_audio_buffer.clear" => {
                if self.pending_audio() {
                    let message = "audio was already passed on and cannot be taken back";
                    return Err(refuse("unsupported_event", message));
                }
                self.emit(out, "input_audio_buffer.cleared", json!({}));
                Ok(())
            }
            "session.update" => self.update(event, out),
            "conversation.item.create" => self.create_item(parse(event)?, out),
            "response.create" => self.create_response(parse(event)?, out),
            "response.cancel" => self.cancel(parse(event)?, out),
            _ => Err(refuse(
                "unsupported_event",
                format!("{kind} is not available for the selected upstream"),
            )),
        }
    }

    fn update(&mut self, event: &[u8], out: &mut Output) -> Result {
        #[derive(Deserialize)]
        struct Update {
            session: Map<String, Value>,
        }
        let patch = parse::<Update>(event)?.session;
        if patch.get("type").is_some_and(|kind| kind != "realtime") {
            let reason = "only realtime sessions are available for the selected upstream";
            return Err(error("session.type", reason).into());
        }
        if patch.get("prompt").is_some_and(|prompt| !prompt.is_null()) {
            let reason = "stored prompts are not available for the selected upstream";
            return Err(error("session.prompt", reason).into());
        }
        if let Some(Value::String(model)) = patch.get("model") {
            self.models.check(model)?;
        }
        let mut object = self.object.clone();
        config::merge(&mut object, &patch, self.models.shown());
        let settings = config::Settings::read(&object)?;
        if self.setup != Setup::Held && !settings.compatible(&self.settings) {
            let message = "the selected upstream takes its configuration once, \
                 update the session before sending content";
            return Err(refuse("session_already_configured", message));
        }
        if settings.input != self.settings.input {
            if self.pending_audio() {
                let message = "the input format cannot change within a message";
                return Err(refuse("invalid_value", message));
            }
            // The clock counts samples, so it has to follow the rate.
            let rates = (
                u64::from(settings.input.rate),
                u64::from(self.settings.input.rate),
            );
            self.clock = self.clock * rates.0 / rates.1;
            self.input.start = self.clock;
            self.uplink = settings.uplink();
        }
        self.settings = settings;
        self.object = object;
        let event = json!({ "session": self.object });
        self.emit(out, "session.updated", event);
        Ok(())
    }

    /// Audio that belongs to no message yet.
    fn pending_audio(&self) -> bool {
        !self.input.committed && self.clock > self.input.start
    }

    fn append_audio(&mut self, audio: String, out: &mut Output) -> Result {
        let samples = self.settings.input.samples(&audio);
        let data = self.uplink.convert(audio)?;
        if self.settings.manual {
            if self.input.committed {
                self.next_input(out);
            }
            if !self.activity {
                self.activity = true;
                self.send(out, json!({ "realtimeInput": { "activityStart": {} } }));
            }
        }
        self.clock += samples;
        self.stream_ended = false;
        let mime = Format::pcm(self.settings.input.rate).mime();
        let audio = json!({ "mimeType": mime, "data": data });
        self.send(out, json!({ "realtimeInput": { "audio": audio } }));
        Ok(())
    }

    fn commit_audio(&mut self, out: &mut Output) -> Result {
        if !self.pending_audio() {
            let message = "the input audio buffer is empty";
            return Err(refuse("input_audio_buffer_commit_empty", message));
        }
        if !self.settings.manual {
            // Gemini closes the message, and answers it like detected speech.
            self.stream_ended = true;
            self.send(out, json!({ "realtimeInput": { "audioStreamEnd": true } }));
        }
        self.commit_input(out);
        Ok(())
    }

    fn create_item(&mut self, event: ConversationItemCreateEvent, out: &mut Output) -> Result {
        if let Some(previous) = event.previous_item_id.flatten()
            && self.last_item.as_ref() != Some(&previous)
        {
            let reason = "items can only be appended to the conversation";
            return Err(error("previous_item_id", reason).into());
        }
        let mut item = serde_json::to_value(&event.item)
            .map_err(|_| error("item", "cannot be represented"))?;
        match event.item {
            ConversationItem::Message(message) => {
                let (role, parts) = self.message(message)?;
                self.send_turn(out, role, parts);
            }
            ConversationItem::RealtimeConversationItemFunctionCall(call) => {
                let args: Map<String, Value> = serde_json::from_str(&call.arguments)
                    .map_err(|_| error("item.arguments", "must be a JSON object"))?;
                let call_id = call.call_id.flatten().unwrap_or_else(|| id("call_"));
                item["call_id"] = call_id.as_str().into();
                let part = json!({ "id": call_id, "name": call.name, "args": args });
                let call = Call {
                    name: call.name,
                    native: false,
                };
                self.calls.insert(call_id, call);
                self.send_turn(out, "model", vec![json!({ "functionCall": part })]);
            }
            ConversationItem::RealtimeConversationItemFunctionCallOutput(output) => {
                self.answer(output.call_id, output.output, out)?;
            }
            _ => return Err(error("item.type", "MCP items are not supported").into()),
        }
        if item["id"].is_null() {
            item["id"] = id("item_").into();
        }
        item["object"] = "realtime.item".into();
        item["status"] = "completed".into();
        self.add_item(out, item);
        Ok(())
    }

    fn send_turn(&mut self, out: &mut Output, role: &str, parts: Vec<Value>) {
        let turns = json!([{ "role": role, "parts": parts }]);
        self.send_content(out, json!({ "turns": turns, "turnComplete": false }));
    }

    fn message(&self, message: Message) -> Result<(&'static str, Vec<Value>)> {
        let missing = |field: &str| Refusal::from(error(field, "required"));
        let mut parts = Vec::new();
        let role = match message {
            Message::System(message) => {
                for content in message.content {
                    let text = content.text.flatten();
                    parts.push(json!({ "text": text.ok_or_else(|| missing("content.text"))? }));
                }
                "user"
            }
            Message::User(message) => {
                for content in message.content {
                    let kind = content.type_.flatten();
                    parts.push(match kind.ok_or_else(|| missing("content.type"))? {
                        UserContent::InputText => {
                            let text = content.text.flatten();
                            json!({ "text": text.ok_or_else(|| missing("content.text"))? })
                        }
                        UserContent::InputImage => {
                            let url = content.image_url.flatten();
                            config::image(&url.ok_or_else(|| missing("content.image_url"))?)?
                        }
                        UserContent::InputAudio => {
                            let audio = content.audio.flatten();
                            let audio = audio.ok_or_else(|| missing("content.audio"))?;
                            let format = self.settings.input;
                            let target = Format::pcm(format.rate);
                            let data = Transcoder::new(format, target)?.convert(audio)?;
                            json!({ "inlineData": { "mimeType": target.mime(), "data": data } })
                        }
                    });
                }
                "user"
            }
            Message::Assistant(message) => {
                for content in message.content {
                    let text = content.text.flatten().or(content.transcript.flatten());
                    let reason = "assistant audio needs a transcript";
                    let text = text.ok_or_else(|| error("content", reason))?;
                    parts.push(json!({ "text": text }));
                }
                "model"
            }
        };
        if parts.is_empty() {
            return Err(missing("content"));
        }
        Ok((role, parts))
    }

    fn answer(&mut self, call_id: String, output: String, out: &mut Output) -> Result {
        let Some(call) = self.calls.get(&call_id) else {
            let reason = "no open call has this ID, the upstream may have cancelled it";
            return Err(error("item.call_id", reason).into());
        };
        let native = call.native;
        if native && self.outputs_size + output.len() > self.limit {
            return Err(oversized("item.output").into());
        }
        self.outputs_size += if native { output.len() } else { 0 };
        let response = match serde_json::from_str(&output) {
            Ok(Value::Object(object)) => Value::Object(object),
            _ => json!({ "output": output }),
        };
        let response = json!({ "id": call_id, "name": call.name, "response": response });
        self.calls.remove(&call_id);
        if native {
            self.outputs.push(response);
        } else {
            self.send_turn(out, "user", vec![json!({ "functionResponse": response })]);
        }
        Ok(())
    }

    fn create_response(&mut self, event: ResponseCreateEvent, out: &mut Output) -> Result {
        if self.response.is_some() {
            let code = "conversation_already_has_active_response";
            return Err(refuse(code, "wait for the active response or cancel it"));
        }
        let metadata = match event.response.flatten() {
            Some(params) => self.metadata(params)?,
            None => Value::Null,
        };
        if self.settings.manual && self.pending_audio() {
            let message = "commit the input audio buffer before creating a response";
            return Err(refuse("input_audio_buffer_not_committed", message));
        }
        self.requested = Some(metadata);
        // Any of these makes Gemini answer everything it received so far.
        let answered = !self.outputs.is_empty();
        if answered {
            self.outputs_size = 0;
            let responses = std::mem::take(&mut self.outputs);
            self.send(
                out,
                json!({ "toolResponse": { "functionResponses": responses } }),
            );
        }
        if self.activity {
            self.activity = false;
            self.send(out, json!({ "realtimeInput": { "activityEnd": {} } }));
        } else if !std::mem::take(&mut self.stream_ended) && !answered {
            self.send_content(out, json!({ "turnComplete": true }));
        }
        Ok(())
    }

    /// The options of a single response. Gemini has none, so they can only
    /// repeat the session.
    fn metadata(&self, params: RealtimeResponseCreateParams) -> Result<Value> {
        let metadata = json!(params.metadata.flatten());
        let params = RealtimeResponseCreateParams {
            metadata: None,
            ..params
        };
        let Ok(Value::Object(params)) = serde_json::to_value(params) else {
            return Err(error("response", "cannot be represented").into());
        };
        for (field, value) in params {
            let same = value.is_null()
                || self.object.get(&field) == Some(&value)
                || field == "conversation" && value == "auto";
            if !same {
                let reason = "the selected upstream has no options for a single response";
                return Err(error(&format!("response.{field}"), reason).into());
            }
        }
        Ok(metadata)
    }

    /// New content stops Gemini, even if there is none.
    fn cancel(&mut self, event: ResponseCancelEvent, out: &mut Output) -> Result {
        let wanted = event.response_id.flatten();
        let active = match (&self.response, &wanted) {
            (Some(response), Some(id)) => response.id == *id,
            (None, Some(_)) => false,
            (response, None) => response.is_some() || self.requested.is_some(),
        };
        if !active {
            let message = "there is no such active response";
            return Err(refuse("response_cancel_not_active", message));
        }
        self.stopped = true;
        self.send(out, json!({ "clientContent": { "turnComplete": false } }));
        Ok(())
    }
}
