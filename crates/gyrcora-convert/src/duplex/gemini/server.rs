//! Events of the Realtime upstream. Those about the structure of items and
//! content parts are skipped, because Gemini has no counterpart.
use super::{CANCEL, CREATE, Reply, Session};
use crate::{
    ConversionError,
    duplex::{
        link::{Output, parse},
        pcm::PCM_24K,
    },
    family::error,
};
use gyrcora_protocol::openai::realtime::{
    ConversationItem, RealtimeError, RealtimeResponse, RealtimeResponseStatusReason as Reason,
    RealtimeResponseStatusValue as Status, RealtimeResponseUsage,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{borrow::Cow, time::Duration};
use web_time::Instant;

type Result<T = ()> = std::result::Result<T, ConversionError>;

/// The fields of all events that are used here.
#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    delta: Option<Cow<'a, str>>,
    #[serde(borrow)]
    transcript: Option<Cow<'a, str>>,
    item_id: Option<String>,
}

#[derive(Deserialize)]
struct Created {
    session: Identified,
}

#[derive(Deserialize)]
struct Identified {
    id: Option<String>,
}

#[derive(Deserialize)]
struct Done {
    response: RealtimeResponse,
}

#[derive(Deserialize)]
struct Failed {
    error: RealtimeError,
}

fn content(out: &mut Output, content: Value) {
    out.reply(json!({ "serverContent": content }));
}

impl Session {
    pub(super) fn deliver(&mut self, bytes: &[u8], out: &mut Output) -> Result {
        let event: Event = parse(bytes)?;
        let delta = event.delta.filter(|delta| !delta.is_empty());
        match &*event.kind {
            "session.updated" if !self.configured => {
                self.configured = true;
                let session = parse::<Created>(bytes)?.session;
                let complete = session
                    .id
                    .map_or(json!({}), |id| json!({ "sessionId": id }));
                out.reply(json!({ "setupComplete": complete }));
            }
            "response.created" => {
                self.reply = Reply::Active;
                self.interrupted = false;
            }
            "response.output_audio.delta" => {
                if let Some(data) = delta {
                    self.played(PCM_24K.samples(&data));
                    let blob = json!({ "mimeType": PCM_24K.mime(), "data": data });
                    content(
                        out,
                        json!({ "modelTurn": { "parts": [{ "inlineData": blob }] } }),
                    );
                }
            }
            "response.output_text.delta" => {
                if let Some(text) = delta {
                    content(out, json!({ "modelTurn": { "parts": [{ "text": text }] } }));
                }
            }
            "response.output_audio_transcript.delta" => {
                if let Some(text) = delta
                    && self.settings.is_some_and(|s| s.transcripts)
                {
                    content(out, json!({ "outputTranscription": { "text": text } }));
                }
            }
            "response.done" => self.finish(parse::<Done>(bytes)?.response, out),
            "input_audio_buffer.speech_started" => {
                self.speaking = true;
                let playing = self.playback.is_some_and(|end| Instant::now() < end);
                if self.settings.is_some_and(|s| s.interrupts)
                    && (self.reply == Reply::Active || playing)
                {
                    self.interrupt(out);
                }
            }
            "input_audio_buffer.speech_stopped" => {
                self.speaking = false;
                self.pending = 0;
            }
            "conversation.item.input_audio_transcription.delta" => {
                if let Some(text) = delta {
                    self.transcribed = event.item_id;
                    content(out, json!({ "inputTranscription": { "text": text } }));
                }
            }
            "conversation.item.input_audio_transcription.completed" => {
                let mut transcription = json!({ "finished": true });
                // Some models only report the whole text.
                if self.transcribed.is_none() || self.transcribed != event.item_id {
                    transcription["text"] = event.transcript.unwrap_or_default().into();
                }
                self.transcribed = None;
                content(out, json!({ "inputTranscription": transcription }));
            }
            "error" => self.reject(parse::<Failed>(bytes)?.error, out),
            _ => {}
        }
        Ok(())
    }

    fn played(&mut self, samples: u64) {
        let now = Instant::now();
        let start = self.playback.map_or(now, |end| end.max(now));
        self.playback = Some(start + Duration::from_millis(PCM_24K.millis(samples)));
    }

    /// Clients discard the audio they have not played yet.
    fn interrupt(&mut self, out: &mut Output) {
        self.playback = None;
        if !std::mem::replace(&mut self.interrupted, true) {
            content(out, json!({ "interrupted": true }));
        }
    }

    fn finish(&mut self, response: RealtimeResponse, out: &mut Output) {
        self.reply = Reply::Idle;
        let usage = response.usage.flatten().map(usage);
        let measured = usage.is_some();
        let report = |out: &mut Output, mut message: Value| {
            if let Some(usage) = usage {
                message["usageMetadata"] = usage;
            }
            out.reply(message);
        };
        let status = response.status.flatten().unwrap_or(Status::Completed);
        let details = response.status_details.flatten();
        let mut end = json!({ "turnComplete": true });
        match status {
            Status::Completed | Status::InProgress => {
                let calls = match calls(response.output.flatten().unwrap_or_default()) {
                    Ok(calls) => calls,
                    Err(error) => return out.close(1011, &error.reason),
                };
                if !calls.is_empty() {
                    let ids = calls.iter().filter_map(|call| call["id"].as_str());
                    self.calls.extend(ids.map(str::to_owned));
                    // The turn goes on with the answers.
                    return report(out, json!({ "toolCall": { "functionCalls": calls } }));
                }
                content(out, json!({ "generationComplete": true }));
            }
            Status::Cancelled => self.interrupt(out),
            Status::Incomplete => {
                let reason = details.and_then(|details| details.reason.flatten());
                if reason == Some(Reason::ContentFilter) {
                    end["turnCompleteReason"] = "GENERATED_CONTENT_SAFETY".into();
                }
                content(out, json!({ "generationComplete": true }));
            }
            Status::Failed => {
                let code = details.and_then(|d| d.error.flatten()?.code.flatten());
                let code = code.as_deref().unwrap_or("unknown error");
                if measured {
                    report(out, json!({}));
                }
                return out.close(1011, &format!("the upstream response failed: {code}"));
            }
        }
        report(out, json!({ "serverContent": end }));
    }

    fn reject(&mut self, error: RealtimeError, out: &mut Output) {
        let event = error.event_id.flatten().unwrap_or_default();
        let code = error.code.flatten().unwrap_or_default();
        if event.starts_with(CANCEL) {
            // The response had just ended.
            return;
        }
        if event.starts_with(CREATE) && code == "conversation_already_has_active_response" {
            // Detected speech was faster. Ask again after its response.
            return self.request_response(out);
        }
        let refused = matches!(code.as_str(), "access_denied" | "limit_exceeded");
        let status = match error.type_.as_str() {
            _ if refused => 1008,
            "invalid_request_error" => 1007,
            _ => 1011,
        };
        out.close(status, &error.message);
    }
}

fn calls(output: Vec<ConversationItem>) -> Result<Vec<Value>> {
    let mut calls = Vec::new();
    for item in output {
        if let ConversationItem::RealtimeConversationItemFunctionCall(call) = item {
            let args: Value = serde_json::from_str(&call.arguments)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| error("arguments", "the model produced invalid tool arguments"))?;
            let id = call.call_id.flatten();
            calls.push(json!({ "id": id, "name": call.name, "args": args }));
        }
    }
    Ok(calls)
}

fn usage(usage: RealtimeResponseUsage) -> Value {
    let details = |counts: [(&str, Option<i64>); 3]| -> Option<Vec<Value>> {
        let counts = counts
            .into_iter()
            .filter_map(|(modality, count)| Some((modality, count?)));
        let details: Vec<Value> = counts
            .map(|(modality, count)| json!({ "modality": modality, "tokenCount": count }))
            .collect();
        (!details.is_empty()).then_some(details)
    };
    let mut metadata = serde_json::Map::new();
    let mut set = |name: &str, value: Value| {
        if !value.is_null() {
            metadata.insert(name.into(), value);
        }
    };
    set("promptTokenCount", json!(usage.input_tokens.flatten()));
    set("responseTokenCount", json!(usage.output_tokens.flatten()));
    set("totalTokenCount", json!(usage.total_tokens.flatten()));
    if let Some(input) = usage.input_token_details.flatten() {
        set(
            "cachedContentTokenCount",
            json!(input.cached_tokens.flatten()),
        );
        set(
            "promptTokensDetails",
            json!(details([
                ("TEXT", input.text_tokens.flatten()),
                ("AUDIO", input.audio_tokens.flatten()),
                ("IMAGE", input.image_tokens.flatten()),
            ])),
        );
        if let Some(cached) = input.cached_tokens_details.flatten() {
            set(
                "cacheTokensDetails",
                json!(details([
                    ("TEXT", cached.text_tokens.flatten()),
                    ("AUDIO", cached.audio_tokens.flatten()),
                    ("IMAGE", cached.image_tokens.flatten()),
                ])),
            );
        }
    }
    if let Some(output) = usage.output_token_details.flatten() {
        set(
            "responseTokensDetails",
            json!(details([
                ("TEXT", output.text_tokens.flatten()),
                ("AUDIO", output.audio_tokens.flatten()),
                ("IMAGE", None),
            ])),
        );
    }
    metadata.into()
}
