//! Messages of the Gemini client.
use super::{Session, setup};
use crate::{
    ConversionError,
    duplex::{
        link::{Output, parse},
        pcm::{Format, PCM_24K, Transcoder},
    },
    family::error,
};
use gyrcora_protocol::gemini::{
    FunctionResponse,
    content::Scheduling,
    live::{
        BidiGenerateContentClientContent as ClientContent,
        BidiGenerateContentRealtimeInput as RealtimeInput, LiveBlob, LiveClientMessage,
        LiveContent, LivePart,
    },
};
use serde_json::{Value, json};

type Result<T = ()> = std::result::Result<T, ConversionError>;

/// Realtime refuses to commit less than 100 ms.
const SHORTEST_INPUT: u64 = PCM_24K.rate as u64 / 10;

impl Session {
    pub(super) fn receive(&mut self, event: &[u8], out: &mut Output) -> Result {
        let message: LiveClientMessage = parse(event)?;
        if let Some(setup) = message.setup {
            if self.settings.is_some() {
                return Err(error("setup", "can only be sent once"));
            }
            let (settings, session) = setup::convert(setup, &self.models)?;
            self.settings = Some(settings);
            out.send(json!({ "type": "session.update", "session": session }));
        } else if self.settings.is_none() {
            return Err(error("setup", "must be the first message"));
        }
        if let Some(content) = message.client_content {
            self.client_content(content, out)?;
        }
        if let Some(input) = message.realtime_input {
            self.realtime_input(input, out)?;
        }
        if let Some(response) = message.tool_response {
            self.tool_response(response.function_responses.unwrap_or_default(), out)?;
        }
        Ok(())
    }

    fn client_content(&mut self, content: ClientContent, out: &mut Output) -> Result {
        self.cancel_response(out);
        for turn in content.turns.into_iter().flatten() {
            for item in items(turn)? {
                Self::create_item(out, item);
            }
        }
        if content.turn_complete == Some(true) {
            self.request_response(out);
        }
        Ok(())
    }

    fn realtime_input(&mut self, input: RealtimeInput, out: &mut Output) -> Result {
        let (manual, interrupts) = self
            .settings
            .map_or((false, true), |s| (s.manual, s.interrupts));
        if input.activity_start.is_some() {
            if !manual {
                let reason = "requires disabled automatic activity detection";
                return Err(error("realtimeInput.activityStart", reason));
            }
            self.activity = true;
            self.pending = 0;
            if interrupts {
                self.cancel_response(out);
            }
        }
        let blobs = input
            .media_chunks
            .into_iter()
            .flatten()
            .chain(input.audio)
            .chain(input.video);
        for blob in blobs {
            self.media(blob, manual, out)?;
        }
        if let Some(text) = input.text {
            self.cancel_response(out);
            let content = json!([{ "type": "input_text", "text": text }]);
            Self::create_item(out, message("user", content));
            self.request_response(out);
        }
        if input.activity_end.is_some() {
            if !std::mem::take(&mut self.activity) {
                return Err(error(
                    "realtimeInput.activityEnd",
                    "no activity was started",
                ));
            }
            self.end_activity(out);
        }
        if input.audio_stream_end == Some(true) {
            if manual {
                let reason = "requires automatic activity detection";
                return Err(error("realtimeInput.audioStreamEnd", reason));
            }
            // Without more audio, silence would never be detected.
            if std::mem::take(&mut self.speaking) {
                self.end_activity(out);
            }
        }
        Ok(())
    }

    fn end_activity(&mut self, out: &mut Output) {
        if self.pending < SHORTEST_INPUT {
            // Too short to say anything, so the turn ends without an answer.
            out.send(json!({ "type": "input_audio_buffer.clear" }));
            out.reply(json!({ "serverContent": { "turnComplete": true } }));
        } else {
            out.send(json!({ "type": "input_audio_buffer.commit" }));
            self.request_response(out);
        }
        self.pending = 0;
    }

    fn media(&mut self, blob: LiveBlob, manual: bool, out: &mut Output) -> Result {
        let mime = blob.mime_type.unwrap_or_default();
        let data = blob.data.unwrap_or_default();
        if mime.starts_with("image/") {
            Self::create_item(out, message("user", json!([image(&mime, &data)])));
            return Ok(());
        }
        let format = Format::from_mime(&mime, 16_000)?;
        // Without automatic detection, only marked audio is part of a turn.
        if manual && !self.activity {
            return Ok(());
        }
        let audio = self.convert_audio(format, data)?;
        if !audio.is_empty() {
            self.pending += PCM_24K.samples(&audio);
            out.send(json!({ "type": "input_audio_buffer.append", "audio": audio }));
        }
        Ok(())
    }

    fn tool_response(&mut self, responses: Vec<FunctionResponse>, out: &mut Output) -> Result {
        let mut silent = true;
        for response in responses {
            let field = "toolResponse.functionResponses";
            let Some(id) = response.id.filter(|id| self.calls.remove(id)) else {
                return Err(error(field, "no open call has this ID"));
            };
            if response.will_continue == Some(true) || response.parts.is_some() {
                return Err(error(field, "only one complete JSON result is supported"));
            }
            silent &= response.scheduling == Some(Scheduling::Silent);
            Self::create_item(out, tool_output(&id, response.response));
        }
        if self.calls.is_empty() && !silent {
            self.request_response(out);
        }
        Ok(())
    }
}

fn message(role: &str, content: Value) -> Value {
    json!({ "type": "message", "role": role, "content": content })
}

fn image(mime: &str, data: &str) -> Value {
    json!({ "type": "input_image", "image_url": format!("data:{mime};base64,{data}") })
}

fn tool_output(call_id: &str, response: gyrcora_protocol::JsonObject) -> Value {
    let output = Value::Object(response).to_string();
    json!({ "type": "function_call_output", "call_id": call_id, "output": output })
}

/// Calls and their results are items of their own. Thoughts stay out.
fn items(turn: LiveContent) -> Result<Vec<Value>> {
    let assistant = match turn.role.as_deref() {
        None | Some("user") => false,
        Some("model") => true,
        Some(_) => return Err(error("clientContent.turns.role", "must be user or model")),
    };
    let role = if assistant { "assistant" } else { "user" };
    let mut items = Vec::new();
    let mut content = Vec::new();
    for part in turn.parts.into_iter().flatten() {
        if part.thought == Some(true) {
            continue;
        }
        let missing = || error("clientContent.turns.parts", "tool parts need an ID");
        let item = match part {
            LivePart {
                text: Some(text), ..
            } => {
                let kind = if assistant {
                    "output_text"
                } else {
                    "input_text"
                };
                content.push(json!({ "type": kind, "text": text }));
                continue;
            }
            LivePart {
                inline_data: Some(blob),
                ..
            } if !assistant => {
                content.push(inline(blob)?);
                continue;
            }
            LivePart {
                function_call: Some(call),
                ..
            } => json!({
                "type": "function_call",
                "call_id": call.id.ok_or_else(missing)?,
                "name": call.name,
                "arguments": Value::from(call.args.unwrap_or_default()).to_string(),
            }),
            LivePart {
                function_response: Some(response),
                ..
            } => tool_output(&response.id.ok_or_else(missing)?, response.response),
            _ => {
                let reason = "this kind of part is not supported";
                return Err(error("clientContent.turns.parts", reason));
            }
        };
        if !content.is_empty() {
            items.push(message(role, std::mem::take(&mut content).into()));
        }
        items.push(item);
    }
    if !content.is_empty() {
        items.push(message(role, content.into()));
    }
    Ok(items)
}

fn inline(blob: LiveBlob) -> Result<Value> {
    let mime = blob.mime_type.unwrap_or_default();
    let data = blob.data.unwrap_or_default();
    if mime.starts_with("image/") {
        return Ok(image(&mime, &data));
    }
    let format = Format::from_mime(&mime, 16_000)?;
    let audio = Transcoder::new(format, PCM_24K)?.convert(data)?;
    Ok(json!({ "type": "input_audio", "audio": audio }))
}
