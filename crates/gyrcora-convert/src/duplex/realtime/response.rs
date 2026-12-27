//! The response object that Realtime clients see around one Gemini turn.
use super::Session;
use crate::{
    ConversionError,
    duplex::{
        link::Output,
        pcm::{Format, Transcoder, oversized},
    },
    family::id,
};
use gyrcora_protocol::gemini::{
    FunctionCall, content::Modality, count_tokens::ModalityTokenCount, live::LiveUsageMetadata,
};
use serde_json::{Value, json};

type Result<T = ()> = std::result::Result<T, ConversionError>;

pub(super) struct Response {
    pub id: String,
    metadata: Value,
    /// Completed items, repeated at the end.
    output: Vec<Value>,
    message: Option<Message>,
    speech: Option<Transcoder>,
    /// Bytes of text kept for the closing events.
    size: usize,
}

struct Message {
    id: String,
    content: Vec<Value>,
    part: Option<Part>,
}

struct Part {
    kind: Kind,
    /// The text itself, or the transcript of the audio.
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Audio,
    Text,
}

impl Kind {
    fn events(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Audio => (
                "transcript",
                "response.output_audio_transcript.delta",
                "response.output_audio_transcript.done",
            ),
            Self::Text => (
                "text",
                "response.output_text.delta",
                "response.output_text.done",
            ),
        }
    }

    fn part(self, text: &str) -> Value {
        match self {
            Self::Audio => json!({ "type": "audio", "transcript": text }),
            Self::Text => json!({ "type": "text", "text": text }),
        }
    }

    fn content(self, text: &str) -> Value {
        match self {
            Self::Audio => json!({ "type": "output_audio", "transcript": text }),
            Self::Text => json!({ "type": "output_text", "text": text }),
        }
    }
}

/// How a response ended, in the words of Realtime.
pub(super) struct End {
    pub status: &'static str,
    pub reason: Option<&'static str>,
    pub code: Option<String>,
}

impl End {
    pub const COMPLETED: Self = Self {
        status: "completed",
        reason: None,
        code: None,
    };

    pub fn cancelled(reason: &'static str) -> Self {
        Self {
            status: "cancelled",
            reason: Some(reason),
            code: None,
        }
    }
}

fn message_item(id: &str, status: &str, content: &[Value]) -> Value {
    json!({
        "id": id, "object": "realtime.item", "type": "message", "status": status,
        "role": "assistant", "content": content,
    })
}

impl Session {
    pub(super) fn begin_response(&mut self, out: &mut Output) {
        if self.response.is_some() {
            return;
        }
        self.tail = false;
        // Without a request, only speech can have made Gemini talk.
        let spoken = self.requested.is_none();
        if !self.settings.manual && !self.input.committed {
            let heard = self.input.started || !self.input.transcript.is_empty();
            if heard || spoken && self.clock > self.input.start {
                self.stop_speech(out, None);
                if !self.input.committed {
                    self.commit_input(out);
                }
            }
        }
        let response = Response {
            id: id("resp_"),
            metadata: self.requested.take().unwrap_or_default(),
            output: Vec::new(),
            message: None,
            speech: None,
            size: 0,
        };
        let body = self.response_body(&response, "in_progress", Value::Null, Value::Null);
        self.response = Some(response);
        self.emit(out, "response.created", json!({ "response": body }));
    }

    fn response_body(
        &self,
        response: &Response,
        status: &str,
        details: Value,
        usage: Value,
    ) -> Value {
        json!({
            "id": response.id,
            "object": "realtime.response",
            "status": status,
            "status_details": details,
            "output": response.output,
            "output_modalities": self.object["output_modalities"],
            "max_output_tokens": self.object["max_output_tokens"],
            "audio": { "output": self.object["audio"]["output"] },
            "metadata": response.metadata,
            "usage": usage,
        })
    }

    /// An event about the open content part.
    fn emit_part(&self, out: &mut Output, kind: &str, field: Option<(&str, Value)>) {
        let Some(response) = &self.response else {
            return;
        };
        let message = response.message.as_ref();
        let mut event = json!({
            "response_id": response.id,
            "item_id": message.map(|m| &m.id),
            "output_index": response.output.len(),
            "content_index": message.map(|m| m.content.len()),
        });
        if let Some((name, value)) = field {
            event[name] = value;
        }
        self.emit(out, kind, event);
    }

    fn emit_item(&mut self, out: &mut Output, done: bool, item: &Value) {
        let Some(response) = &self.response else {
            return;
        };
        let event = json!({
            "response_id": response.id, "output_index": response.output.len(), "item": item,
        });
        let conversation = json!({ "previous_item_id": self.last_item, "item": item });
        if done {
            self.emit(out, "response.output_item.done", event);
            self.emit(out, "conversation.item.done", conversation);
            self.last_item = item["id"].as_str().map(str::to_owned);
            if let Some(response) = &mut self.response {
                response.output.push(item.clone());
            }
        } else {
            self.emit(out, "response.output_item.added", event);
            self.emit(out, "conversation.item.added", conversation);
        }
    }

    /// Begin the message and the content part that the next output needs.
    fn open_part(&mut self, out: &mut Output, kind: Kind) {
        self.begin_response(out);
        let part = |response: &Response| Some(response.message.as_ref()?.part.as_ref()?.kind);
        let Some(response) = &mut self.response else {
            return;
        };
        if part(response) == Some(kind) {
            return;
        }
        if response.message.is_none() {
            let message = Message {
                id: id("item_"),
                content: Vec::new(),
                part: None,
            };
            let item = message_item(&message.id, "in_progress", &[]);
            response.message = Some(message);
            self.emit_item(out, false, &item);
        }
        self.close_part(out);
        if let Some(message) = self.response.as_mut().and_then(|r| r.message.as_mut()) {
            message.part = Some(Part {
                kind,
                text: String::new(),
            });
        }
        let part = kind.part("");
        self.emit_part(out, "response.content_part.added", Some(("part", part)));
    }

    fn close_part(&mut self, out: &mut Output) {
        let part = self
            .response
            .as_mut()
            .and_then(|r| r.message.as_mut()?.part.take());
        let Some(part) = part else {
            return;
        };
        if part.kind == Kind::Audio {
            self.emit_part(out, "response.output_audio.done", None);
        }
        let (field, _, done) = part.kind.events();
        self.emit_part(out, done, Some((field, part.text.as_str().into())));
        let closed = part.kind.part(&part.text);
        self.emit_part(out, "response.content_part.done", Some(("part", closed)));
        if let Some(message) = self.response.as_mut().and_then(|r| r.message.as_mut()) {
            message.content.push(part.kind.content(&part.text));
        }
    }

    fn close_message(&mut self, out: &mut Output, status: &str) {
        self.close_part(out);
        if let Some(message) = self.response.as_mut().and_then(|r| r.message.take()) {
            let item = message_item(&message.id, status, &message.content);
            self.emit_item(out, true, &item);
        }
    }

    pub(super) fn write_text(&mut self, out: &mut Output, kind: Kind, text: String) -> Result {
        self.open_part(out, kind);
        let limit = self.limit;
        if let Some(response) = &mut self.response {
            response.size += text.len();
            if response.size > limit {
                return Err(oversized("response"));
            }
            if let Some(part) = response.message.as_mut().and_then(|m| m.part.as_mut()) {
                part.text.push_str(&text);
            }
        }
        self.emit_part(out, kind.events().1, Some(("delta", text.into())));
        Ok(())
    }

    pub(super) fn write_audio(&mut self, out: &mut Output, from: Format, data: String) -> Result {
        self.open_part(out, Kind::Audio);
        let to = self.settings.output;
        let Some(response) = &mut self.response else {
            return Ok(());
        };
        let speech = match &mut response.speech {
            Some(speech) if speech.source() == from => speech,
            speech => speech.insert(Transcoder::new(from, to)?),
        };
        let data = speech.convert(data)?;
        self.emit_part(
            out,
            "response.output_audio.delta",
            Some(("delta", data.into())),
        );
        Ok(())
    }

    pub(super) fn write_call(&mut self, out: &mut Output, call: FunctionCall) -> Result {
        self.begin_response(out);
        self.close_message(out, "completed");
        let call_id = call.id.unwrap_or_else(|| id("call_"));
        let arguments = Value::from(call.args.unwrap_or_default()).to_string();
        let item_id = id("item_");
        let item = |status: &str, arguments: &str| {
            json!({
                "id": item_id, "object": "realtime.item", "type": "function_call",
                "status": status, "call_id": call_id, "name": call.name, "arguments": arguments,
            })
        };
        let limit = self.limit;
        let Some(response) = &mut self.response else {
            return Ok(());
        };
        response.size += arguments.len();
        if response.size > limit {
            return Err(oversized("response"));
        }
        let mut delta = json!({
            "response_id": response.id, "item_id": item_id, "call_id": call_id,
            "output_index": response.output.len(), "delta": arguments,
        });
        self.emit_item(out, false, &item("in_progress", ""));
        self.emit(out, "response.function_call_arguments.delta", delta.clone());
        if let Value::Object(fields) = &mut delta {
            fields.remove("delta");
        }
        delta["arguments"] = arguments.as_str().into();
        delta["name"] = call.name.as_str().into();
        self.emit(out, "response.function_call_arguments.done", delta);
        self.emit_item(out, true, &item("completed", &arguments));
        let call = super::Call {
            name: call.name,
            native: true,
        };
        self.calls.insert(call_id, call);
        Ok(())
    }

    pub(super) fn end_response(&mut self, out: &mut Output, end: End) {
        let complete = end.status == "completed";
        self.close_message(out, if complete { "completed" } else { "incomplete" });
        self.stopped = false;
        let usage = self.usage.take().map_or(Value::Null, usage);
        let Some(response) = self.response.take() else {
            return;
        };
        let details = if complete {
            Value::Null
        } else {
            let error = end
                .code
                .map(|code| json!({ "type": "server_error", "code": code }));
            json!({ "type": end.status, "reason": end.reason, "error": error })
        };
        let body = self.response_body(&response, end.status, details, usage);
        self.emit(out, "response.done", json!({ "response": body }));
    }
}

fn usage(usage: LiveUsageMetadata) -> Value {
    let sum = |counts: &[Option<i64>]| counts.iter().flatten().sum::<i64>();
    let count = |lists: &[&Option<Vec<ModalityTokenCount>>], modalities: &[Modality]| {
        let counts = lists.iter().filter_map(|list| list.as_ref()).flatten();
        let counts = counts.filter(|c| c.modality.as_ref().is_some_and(|m| modalities.contains(m)));
        counts.filter_map(|c| c.token_count).sum::<i64>()
    };
    let (text, audio) = (
        &[Modality::Text, Modality::Document][..],
        &[Modality::Audio][..],
    );
    let image = &[Modality::Image, Modality::Video][..];

    let input = sum(&[usage.prompt_token_count, usage.tool_use_prompt_token_count]);
    let output = sum(&[usage.response_token_count, usage.thoughts_token_count]);
    let prompt = [
        &usage.prompt_tokens_details,
        &usage.tool_use_prompt_tokens_details,
    ];
    let cached = [&usage.cache_tokens_details];
    let response = [&usage.response_tokens_details];
    let mut input_details =
        json!({ "cached_tokens": usage.cached_content_token_count.unwrap_or(0) });
    if prompt.iter().any(|details| details.is_some()) {
        input_details["text_tokens"] = count(&prompt, text).into();
        input_details["audio_tokens"] = count(&prompt, audio).into();
        input_details["image_tokens"] = count(&prompt, image).into();
    }
    if cached[0].is_some() {
        input_details["cached_tokens_details"] = json!({
            "text_tokens": count(&cached, text),
            "audio_tokens": count(&cached, audio),
            "image_tokens": count(&cached, image),
        });
    }
    let output_details = response[0].as_ref().map(|_| {
        let thoughts = usage.thoughts_token_count.unwrap_or(0);
        json!({
            "text_tokens": count(&response, text) + thoughts,
            "audio_tokens": count(&response, audio),
        })
    });
    json!({
        "total_tokens": usage.total_token_count.unwrap_or(input + output),
        "input_tokens": input,
        "output_tokens": output,
        "input_token_details": input_details,
        "output_token_details": output_details,
    })
}
