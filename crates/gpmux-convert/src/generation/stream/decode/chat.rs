//! Chat chunks have no item boundaries. A change of field or tool index implies them.
use super::{
    Decode,
    track::{self, Track},
};
use crate::generation::stream::{
    error,
    native::{Context, Result, index, parse, value},
};
use bytes::Bytes;
use gpmux_ir::generation::*;
use gpmux_protocol::openai::chat::{
    reasoning::{ReasoningDetail, ReasoningDetailKind, visible_reasoning},
    response::FinishReason,
    stream::{
        ChatCompletionChunk, ChunkTokenLogprob, ChunkUsage, DeltaFunctionCall, StreamChoice,
        StreamError,
    },
};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Decoder {
    started: bool,
    tracks: Vec<Track>,
    choices: Vec<Choice>,
    usage: Option<ChunkUsage>,
    service_tier: Value,
}

struct Choice {
    index: usize,
    finish: Option<FinishReason>,
    calls: Vec<Call>,
    signed_calls: Vec<(String, String)>,
}

struct Call {
    /// The legacy `function_call` field has no index.
    index: Option<i64>,
    /// Set once the name is known and the item has started.
    item: Option<usize>,
    id: Option<String>,
    name: String,
    arguments: String,
}

#[derive(serde::Deserialize)]
struct Failure {
    error: StreamError,
}

impl Decode for Decoder {
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let chunk = match parse::<ChatCompletionChunk>(data, "chat.completion.chunk") {
            Ok(chunk) => chunk,
            Err(e) => {
                let Ok(Failure { error }) = serde_json::from_slice(data) else {
                    return Err(e);
                };
                out.push(EventBody::Failed(GenerationError {
                    code: match error.code {
                        Some(Value::String(code)) => Some(code),
                        Some(Value::Number(code)) => Some(code.to_string()),
                        _ => error.type_,
                    },
                    message: error.message,
                    parameter: error.param,
                }));
                return Ok(());
            }
        };
        if !self.started {
            self.started = true;
            if chunk.system_fingerprint.is_some() {
                cx.report
                    .ignored("system_fingerprint", "identifies the upstream backend");
            }
            out.push(EventBody::Started {
                id: Some(chunk.id),
                model: Some(chunk.model),
            });
        }
        cx.unknown("chunk", &chunk.rest);
        if let Some(Some(tier)) = chunk.service_tier {
            self.service_tier = value(&tier, "service_tier")?;
        }
        if chunk.moderation.is_some() {
            cx.report
                .loss("moderation", "moderation results have no equivalent");
        }
        for choice in chunk.choices {
            self.choice(choice, out, cx)?;
        }
        if let Some(Some(usage)) = chunk.usage {
            self.usage = Some(usage);
        }
        Ok(())
    }

    fn end(&mut self, out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        if self.choices.is_empty() || self.choices.iter().any(|c| c.finish.is_none()) {
            return Ok(());
        }
        let mut choices = Vec::new();
        for choice in &self.choices {
            if !choice.signed_calls.is_empty() {
                cx.report.loss(
                    "reasoning_details",
                    "Gemini signature without a matching tool call",
                );
            }
            let track = track::of(&mut self.tracks, choice.index);
            track.close(out);
            for call in &choice.calls {
                let Some(item) = call.item else {
                    return Err(error("tool_calls.function.name", "tool call has no name"));
                };
                track.done(item, None, out);
            }
            choices.push(json!({
                "index": choice.index,
                "finish_reason": value(&choice.finish, "finish_reason")?,
                "logprobs": null,
                "message": {"role": "assistant", "content": null, "refusal": null},
            }));
        }
        let mut body = json!({
            "id": "", "object": "chat.completion", "created": 0, "model": "",
            "choices": choices,
        });
        if let Some(usage) = &self.usage {
            body["usage"] = value(usage, "usage")?;
        }
        if !self.service_tier.is_null() {
            body["service_tier"] = self.service_tier.take();
        }
        let output = cx.decode(body)?;
        track::finish(output, &mut self.tracks, out);
        Ok(())
    }
}

impl Decoder {
    fn choice(
        &mut self,
        choice: StreamChoice,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let number = index(choice.index, "choices.index")?;
        let track = track::of(&mut self.tracks, number);
        let state = match self.choices.iter().position(|c| c.index == number) {
            Some(at) => &mut self.choices[at],
            None => {
                self.choices.push(Choice {
                    index: number,
                    finish: None,
                    calls: Vec::new(),
                    signed_calls: Vec::new(),
                });
                self.choices.last_mut().expect("just pushed")
            }
        };
        cx.unknown("choices", &choice.rest);
        let mut delta = choice.delta;

        let details = &delta.reasoning_details;
        if let Some(text) = visible_reasoning(&delta.reasoning_content, &delta.reasoning, details) {
            track.reasoning(text, out);
        }
        for mut detail in delta.reasoning_details.flatten().into_iter().flatten() {
            if matches!(detail.type_, ReasoningDetailKind::Encrypted)
                && detail.format.as_deref() == Some("google-gemini-v1")
                && let (Some(Some(id)), Some(data)) = (detail.id.take(), detail.data.take())
            {
                cx.hold(id.len() + data.len())?;
                state.signed_calls.push((id, data));
            } else {
                seal(track, detail, out, cx)?;
            }
        }

        let (text, refusal) = match choice.logprobs.flatten() {
            Some(l) => (l.content.flatten(), l.refusal.flatten()),
            None => (None, None),
        };
        if refusal.is_some_and(|l| !l.is_empty()) {
            cx.report.loss(
                "logprobs.refusal",
                "refusal probabilities have no equivalent",
            );
        }
        let probabilities = text.into_iter().flatten().map(logprob).collect();
        track.text(
            delta.content.flatten().unwrap_or_default(),
            probabilities,
            out,
        );
        track.refusal(delta.refusal.flatten().unwrap_or_default(), out);

        // Search models attach URL citations to the text they have just finished.
        if let Some(annotations) = delta.rest.remove("annotations").filter(|a| !a.is_null()) {
            let items = cx.decode_piece(json!({
                "role": "assistant", "content": "", "refusal": null, "annotations": annotations,
            }))?;
            for item in items {
                if let ItemBody::Message(message) = item.body {
                    for citation in message.content.into_iter().flat_map(|p| p.citations) {
                        track.citation(citation, out);
                    }
                }
            }
        }
        cx.unknown("choices.delta", &delta.rest);

        if let Some(function) = delta.function_call.flatten() {
            state.call(track, None, None, function, out, cx)?;
        }
        for call in delta.tool_calls.flatten().into_iter().flatten() {
            let function = call.function.flatten().unwrap_or(DeltaFunctionCall { .. });
            let id = call.id.flatten().filter(|id| !id.is_empty());
            state.call(track, Some(call.index), id, function, out, cx)?;
        }
        if let Some(finish) = choice.finish_reason.flatten() {
            state.finish = Some(finish);
        }
        Ok(())
    }
}

impl Choice {
    fn call(
        &mut self,
        track: &mut Track,
        index: Option<i64>,
        id: Option<String>,
        function: DeltaFunctionCall,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let name = function.name.flatten().filter(|n| !n.is_empty());
        // Some providers reuse one index for every call, so a new ID with a name also
        // starts a call.
        let known = self.calls.iter().rposition(|c| {
            c.index == index && !(name.is_some() && c.id.is_some() && id.is_some() && c.id != id)
        });
        let call = match known {
            Some(at) => &mut self.calls[at],
            None => {
                self.calls.push(Call {
                    index,
                    item: None,
                    id: None,
                    name: String::new(),
                    arguments: String::new(),
                });
                self.calls.last_mut().expect("just pushed")
            }
        };
        if call.id.is_none() {
            call.id = id;
        }
        let arguments = function.arguments.flatten().unwrap_or_default();
        if let Some(item) = call.item {
            track.tool_delta(item, ToolDelta::Arguments(Bytes::from(arguments)), out);
            return Ok(());
        }
        cx.hold(arguments.len())?;
        call.arguments.push_str(&arguments);
        let Some(name) = name else {
            return Ok(());
        };
        call.name = name;
        let id = call
            .id
            .get_or_insert_with(|| crate::generation::id("call_"));
        let details = self.signed_calls.iter().position(|(key,_)|key==id).map(|n|{
            let (key, data)=self.signed_calls.swap_remove(n);
            [json!({"id":key,"type":"reasoning.encrypted","data":data,"format":"google-gemini-v1"})]
        });
        let items = cx.decode_piece(json!({
            "role": "assistant", "content": null, "refusal": null,
            "reasoning_details": details,
            "tool_calls": [{
                "id": id, "type": "function",
                "function": {"name": call.name, "arguments": "{}"},
            }],
        }))?;
        let item = items
            .into_iter()
            .find(|i| matches!(i.body, ItemBody::ToolCall(_)));
        let item = item.ok_or_else(|| error("tool_calls", "tool call was not decoded"))?;
        let item = track.tool(item, out);
        call.item = Some(item);
        let arguments = std::mem::take(&mut call.arguments);
        track.tool_delta(item, ToolDelta::Arguments(Bytes::from(arguments)), out);
        Ok(())
    }
}

/// Details can carry a signature with or without the text it covers.
fn seal(
    track: &mut Track,
    detail: ReasoningDetail,
    out: &mut Vec<EventBody>,
    cx: &mut Context,
) -> Result<()> {
    let signed = detail.signature.as_ref().is_some_and(Option::is_some);
    if !signed && !matches!(detail.type_, ReasoningDetailKind::Encrypted) {
        return Ok(());
    }
    let items = cx.decode_piece(json!({
        "role": "assistant", "content": null, "refusal": null,
        "reasoning_details": [value(&detail, "reasoning_details")?],
    }))?;
    match track::signature(items) {
        Some(item) => {
            track.think(out);
            track.seal = Some(item);
        }
        None => cx
            .report
            .loss("reasoning_details", "the signature could not be kept"),
    }
    Ok(())
}

fn logprob(native: ChunkTokenLogprob) -> Logprob {
    let token = |text, bytes: Option<Option<Vec<i64>>>, logprob| Token {
        text,
        bytes: bytes
            .flatten()
            .map(|b| b.into_iter().map(|b| b as u8).collect()),
        logprob,
    };
    Logprob {
        alternatives: native
            .top_logprobs
            .into_iter()
            .map(|t| token(t.token, t.bytes, t.logprob))
            .collect(),
        token: token(native.token, native.bytes, native.logprob),
    }
}
