//! Messages of the Gemini upstream. One can carry several fields.
//!
//! Fixed losses: thoughts, grounding metadata, interim transcripts and session
//! resumption handles have no place in a Realtime session.
use super::{
    Session, Setup,
    response::{End, Kind},
};
use crate::{
    ConversionError,
    duplex::{
        link::{Output, parse},
        pcm::{Format, oversized},
    },
    family::error,
};
use gyrcora_protocol::gemini::{
    FunctionCall,
    live::{
        BidiGenerateContentServerContent as Content,
        BidiGenerateContentTranscription as Transcription, LiveContent, LiveServerMessage,
        TurnCompleteReason as Reason, VadSignalType, VoiceActivityType,
    },
};
use serde_json::json;

type Result<T = ()> = std::result::Result<T, ConversionError>;

impl Session {
    pub(super) fn deliver(&mut self, event: &[u8], out: &mut Output) -> Result {
        let message: LiveServerMessage = parse(event)?;
        if let Some(failure) = message.rest.get("error") {
            let text = failure["message"]
                .as_str()
                .unwrap_or("the upstream reported an error");
            self.fail(out, "upstream_error", text);
        }
        if message.setup_complete.is_some() {
            self.setup = Setup::Complete;
        }
        if let Some(usage) = message.usage_metadata {
            self.usage = Some(usage);
        }
        if let Some(activity) = message.voice_activity {
            let at = activity.audio_offset.as_deref().and_then(millis);
            match activity.type_ {
                Some(VoiceActivityType::ActivityStart) => self.start_speech(out, at),
                Some(VoiceActivityType::ActivityEnd) => self.stop_speech(out, at),
                _ => {}
            }
        }
        if let Some(signal) = message.voice_activity_detection_signal {
            match signal.vad_signal_type {
                Some(VadSignalType::VadSignalTypeSos) => self.start_speech(out, None),
                Some(VadSignalType::VadSignalTypeEos) => self.stop_speech(out, None),
                _ => {}
            }
        }
        // The turn may end in the same message that carries its last call.
        let mut content = message.server_content;
        let end = content
            .as_mut()
            .map(|c| (c.turn_complete.take(), c.turn_complete_reason.take()));
        let mut calls = Vec::new();
        if let Some(content) = content {
            self.content(content, &mut calls, out)?;
        }
        calls.extend(
            message
                .tool_call
                .and_then(|c| c.function_calls)
                .into_iter()
                .flatten(),
        );
        if !calls.is_empty() {
            for call in calls {
                self.write_call(out, call)?;
            }
            // Gemini pauses the turn here, and the client is to answer.
            self.end_response(out, End::COMPLETED);
        }
        if let Some((Some(true), reason)) = end {
            self.complete(reason, out);
        }
        for id in message
            .tool_call_cancellation
            .and_then(|c| c.ids)
            .into_iter()
            .flatten()
        {
            self.calls.remove(&id);
            self.outputs.retain(|output| output["id"] != id.as_str());
        }
        if let Some(away) = message.go_away {
            let left = away.time_left.unwrap_or_else(|| "a moment".into());
            let message = format!("the upstream ends this session in {left}");
            self.fail(out, "session_expiring", &message);
        }
        Ok(())
    }

    fn content(
        &mut self,
        content: Content,
        calls: &mut Vec<FunctionCall>,
        out: &mut Output,
    ) -> Result {
        if let Some(transcription) = content.input_transcription {
            self.transcribe(transcription, out)?;
        }
        if let Some(turn) = content.model_turn {
            self.model_turn(turn, calls, out)?;
        }
        if let Some(text) = content.output_transcription.and_then(|t| t.text)
            && !text.is_empty()
        {
            self.write_text(out, Kind::Audio, text)?;
        }
        if content.interrupted == Some(true) {
            self.interrupt(out);
        }
        Ok(())
    }

    fn model_turn(
        &mut self,
        turn: LiveContent,
        calls: &mut Vec<FunctionCall>,
        out: &mut Output,
    ) -> Result {
        for part in turn.parts.into_iter().flatten() {
            if part.thought == Some(true) {
                continue;
            }
            if let Some(text) = part.text.filter(|text| !text.is_empty()) {
                self.write_text(out, Kind::Text, text)?;
            }
            if let Some(blob) = part.inline_data {
                let mime = blob.mime_type.as_deref().unwrap_or("audio/pcm");
                let format = Format::from_mime(mime, 24_000)?;
                self.write_audio(out, format, blob.data.unwrap_or_default())?;
            }
            calls.extend(part.function_call);
            if part.executable_code.is_some() || part.code_execution_result.is_some() {
                let reason = "code execution has no place in a Realtime session";
                return Err(error("modelTurn.parts", reason));
            }
        }
        Ok(())
    }

    fn transcribe(&mut self, transcription: Transcription, out: &mut Output) -> Result {
        if let Some(text) = transcription.text.filter(|text| !text.is_empty()) {
            if self.input.transcribed {
                self.next_input(out);
            }
            if !self.input.committed {
                self.start_speech(out, None);
            }
            if self.input.transcript.len() + text.len() > self.limit {
                return Err(oversized("inputTranscription"));
            }
            self.input.transcript.push_str(&text);
            let event = json!({ "item_id": self.input.id, "content_index": 0, "delta": text });
            let kind = "conversation.item.input_audio_transcription.delta";
            self.emit(out, kind, event);
        }
        if transcription.finished == Some(true) {
            self.finish_transcript(out);
        }
        Ok(())
    }

    /// Clients stop their playback on this event.
    fn start_speech(&mut self, out: &mut Output, at: Option<u64>) {
        if self.settings.manual || self.input.started && !self.input.committed {
            return;
        }
        if self.input.committed {
            self.next_input(out);
        }
        self.input.started = true;
        let at = at.unwrap_or_else(|| self.millis(self.clock));
        let event = json!({ "audio_start_ms": at, "item_id": self.input.id });
        self.emit(out, "input_audio_buffer.speech_started", event);
    }

    pub(super) fn stop_speech(&mut self, out: &mut Output, at: Option<u64>) {
        if !std::mem::take(&mut self.input.started) {
            return;
        }
        let at = at.unwrap_or_else(|| self.millis(self.clock));
        let event = json!({ "audio_end_ms": at, "item_id": self.input.id });
        self.emit(out, "input_audio_buffer.speech_stopped", event);
        if !self.input.committed {
            self.commit_input(out);
        }
    }

    fn interrupt(&mut self, out: &mut Output) {
        let stopped = self.stopped;
        if !stopped {
            self.start_speech(out, None);
        } else if self.requested.is_some() {
            // Cancelled before it had any output.
            self.begin_response(out);
        }
        let reason = if stopped {
            "client_cancelled"
        } else {
            "turn_detected"
        };
        self.end_response(out, End::cancelled(reason));
        self.stopped = false;
        self.tail = true;
    }

    fn complete(&mut self, reason: Option<Reason>, out: &mut Output) {
        if std::mem::take(&mut self.tail) {
            self.usage = None;
            return;
        }
        if self.requested.is_some() {
            self.begin_response(out);
        }
        if self.input.committed {
            self.next_input(out);
        }
        self.end_response(out, reason.map_or(End::COMPLETED, end));
    }
}

fn end(reason: Reason) -> End {
    let code = || {
        let name = serde_json::to_value(reason).ok()?;
        Some(name.as_str()?.to_ascii_lowercase())
    };
    match reason {
        Reason::TurnCompleteReasonUnspecified | Reason::NeedMoreInput => End::COMPLETED,
        Reason::MalformedFunctionCall | Reason::MaxRegenerationReached => End {
            status: "failed",
            reason: None,
            code: code(),
        },
        _ => End {
            status: "incomplete",
            reason: Some("content_filter"),
            code: code(),
        },
    }
}

/// A Protobuf duration such as `1.250s`.
fn millis(offset: &str) -> Option<u64> {
    let seconds: f64 = offset.strip_suffix('s')?.parse().ok()?;
    (seconds >= 0.0).then_some((seconds * 1000.0) as u64)
}
