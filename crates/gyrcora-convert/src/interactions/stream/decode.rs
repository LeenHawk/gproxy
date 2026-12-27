use crate::{
    generation::{
        base64, error, id,
        request::{
            controls::seal,
            fields::{Path, parse as typed},
            history::item as wrap,
            media,
        },
        response::cite::{Passage, Segment, locate},
        stream::{
            decode::Decode,
            native::{Context, parse},
            track::{self, Track},
        },
    },
    interactions::{Result, content, response, steps},
};
use bytes::Bytes;
use gyrcora_ir::{
    generation::{
        Citation, Content, EventBody, Item, ItemBody, Json, Sealed, Status, ToolDelta, ToolInput,
    },
    media::{Media, Source},
};
use gyrcora_protocol::{Dialect, gemini::interactions::InteractionDelta};
use serde::Deserialize;
use serde_json::{Map, Value};

/// Events in practice leave out fields that the reference calls required.
#[derive(Deserialize)]
struct Event {
    event_type: Option<String>,
    index: Option<u64>,
    step: Option<Value>,
    delta: Option<InteractionDelta>,
    interaction: Option<Map<String, Value>>,
    continuation_token: Option<Value>,
    usage: Option<Value>,
    total_usage: Option<Value>,
    metadata: Option<Map<String, Value>>,
    error: Option<Value>,
}

#[derive(Default)]
pub(crate) struct Decoder {
    started: bool,
    streamed: bool,
    tracks: Vec<Track>,
    steps: Vec<(u64, Step)>,
    /// A hosted call that waits for its result, so that both reach the client together.
    hosted: Vec<Item>,
    /// Fields of the resource. Later values replace earlier ones.
    interaction: Map<String, Value>,
}

enum Step {
    Output(Answer),
    Thought(Option<Sealed>),
    Call(Box<Call>),
    /// Anything else is only understood once it is complete.
    Whole {
        step: Map<String, Value>,
        arguments: String,
    },
}

#[derive(Default)]
struct Answer {
    audio: Option<Audio>,
    /// The first text of the step. Citations count from its start.
    first: usize,
    /// Citations without a position, or of text that has not arrived.
    citations: Vec<Citation>,
}

/// Audio arrives in pieces of one recording.
struct Audio {
    mime: Option<String>,
    data: Vec<u8>,
}

struct Call {
    /// Set after the call was announced. That waits for the first arguments, because
    /// clients need the signature next to the name.
    item: Option<usize>,
    head: Item,
    /// Arguments that came with the start of the step.
    arguments: Bytes,
    late: Option<Sealed>,
}

impl Decode for Decoder {
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let event: Event = parse(data, "interaction event")?;
        if let Some(failure) = event.error.filter(|error| !error.is_null()) {
            out.push(EventBody::Failed(response::failure(&failure)));
            return Ok(());
        }
        let metadata = event
            .metadata
            .and_then(|mut fields| fields.remove("total_usage"));
        let usage = event.usage.filter(|_| event.index.is_none());
        for (key, value) in [
            ("usage", usage.or(event.total_usage).or(metadata)),
            ("continuation_token", event.continuation_token),
        ] {
            if let Some(value) = value.filter(|value| !value.is_null()) {
                self.interaction.insert(key.into(), value);
            }
        }
        if let Some(interaction) = event.interaction {
            self.interaction.extend(interaction);
        }
        if !std::mem::replace(&mut self.started, true) {
            let text = |key: &str| Some(self.interaction.get(key)?.as_str()?.to_owned());
            out.push(EventBody::Started {
                id: text("id"),
                model: text("model"),
            });
        }
        let index = || {
            event
                .index
                .ok_or_else(|| error("index", "required field is missing"))
        };
        match event.event_type.as_deref().unwrap_or_default() {
            "interaction.created" => {}
            "interaction.status_update" => out.push(EventBody::Status(Status::InProgress)),
            "interaction.completed" => return self.complete(out, cx),
            "step.start" => {
                let step = event
                    .step
                    .ok_or_else(|| error("step", "required field is missing"))?;
                self.start(index()?, step, out, cx)?;
            }
            "step.delta" => {
                let delta = event
                    .delta
                    .ok_or_else(|| error("delta", "required field is missing"))?;
                self.delta(index()?, delta, out, cx)?;
            }
            "step.stop" => self.stop(index()?, out, cx)?,
            other => cx.report.unknown(&format!("event_type.{other}")),
        }
        Ok(())
    }
}

impl Decoder {
    fn track(&mut self) -> &mut Track {
        let track = track::of(&mut self.tracks, 0);
        // Citations count bytes, and other clients need characters.
        track.quotes = true;
        track
    }

    fn start(
        &mut self,
        index: u64,
        step: Value,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        if self.steps.iter().any(|(open, _)| *open == index) {
            return Err(error("step.start", "the step has already started"));
        }
        self.streamed = true;
        let kind = step["type"].as_str().unwrap_or_default().to_owned();
        if !kind.ends_with("_result") {
            self.flush(out);
        }
        let mut step = match step {
            Value::Object(step) => step,
            _ => return Err(error("step", "expected an object")),
        };
        let mut list = |key: &str| match step.remove(key) {
            Some(Value::Array(list)) => list,
            _ => Vec::new(),
        };
        let state = match kind.as_str() {
            "model_output" => {
                let content = list("content");
                let first = self.track().passages.len();
                for block in content {
                    self.content(block, out, cx)?;
                }
                Step::Output(Answer {
                    first,
                    ..Answer::default()
                })
            }
            "thought" => {
                let summary = list("summary");
                let texts = steps::summary(summary, &Path::Root.key("step"), &mut cx.report)?;
                for text in texts {
                    cx.hold(text.len())?;
                    self.track().reasoning(text, out);
                }
                let signature = step.get("signature").and_then(Value::as_str);
                Step::Thought(signature.and_then(signed))
            }
            "function_call" => {
                let mut found = Vec::new();
                let root = Path::Root;
                let at = root.key("step");
                steps::decode(step.into(), &at, &mut found, &mut cx.report)?;
                let mut head = found
                    .pop()
                    .ok_or_else(|| error("step", "the function call was not decoded"))?;
                // Known here in case the signature has to be saved on its own.
                head.id = Some(id("fc_"));
                let arguments = match &head.body {
                    ItemBody::ToolCall(call) => match &call.input {
                        ToolInput::Object(Json(bytes)) if bytes.as_ref() != b"{}" => bytes.clone(),
                        _ => Bytes::new(),
                    },
                    _ => Bytes::new(),
                };
                Step::Call(Box::new(Call {
                    item: None,
                    head,
                    arguments,
                    late: None,
                }))
            }
            _ => Step::Whole {
                step,
                arguments: String::new(),
            },
        };
        self.steps.push((index, state));
        Ok(())
    }

    fn delta(
        &mut self,
        index: u64,
        mut delta: InteractionDelta,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let at = self.steps.iter().position(|(open, _)| *open == index);
        let at = at.ok_or_else(|| error("step.delta", "the step is not open"))?;
        // Taken out so that the track can be borrowed next to it.
        let (_, mut step) = self.steps.swap_remove(at);
        if let Some(usage) = delta.total_usage.take() {
            let usage = serde_json::to_value(usage).map_err(|e| error("usage", e.to_string()))?;
            self.interaction.insert("usage".into(), usage);
        }
        match (&mut step, delta.type_.as_str()) {
            (Step::Output(_), "text") => {
                let text = delta.text.unwrap_or_default();
                cx.hold(text.len())?;
                self.track().text(text, Vec::new(), out);
            }
            (Step::Output(answer), "text_annotation_delta") => {
                let list = match delta.rest.remove("annotations") {
                    Some(Value::Array(list)) => list,
                    _ => Vec::new(),
                };
                let citations =
                    content::annotations(list, &Path::Root.key("delta"), &mut cx.report)?;
                for citation in citations {
                    if let Some(citation) = place(self.track(), answer.first, citation, out) {
                        cx.hold(std::mem::size_of::<Citation>())?;
                        answer.citations.push(citation);
                    }
                }
            }
            (Step::Output(Answer { audio, .. }), "audio") if delta.data.is_some() => {
                let data = delta.data.as_deref().unwrap_or_default();
                let data = base64::decode(data)
                    .ok_or_else(|| error("delta.data", "invalid base64 data"))?;
                cx.hold(data.len())?;
                let number = |key: &str| delta.rest.get(key).and_then(Value::as_u64);
                let mime =
                    content::audio_type(delta.mime_type, number("sample_rate"), number("channels"));
                let audio = audio.get_or_insert(Audio {
                    mime: None,
                    data: Vec::new(),
                });
                audio.mime = audio.mime.take().or(mime);
                audio.data.extend(data);
            }
            (Step::Output(_), "image" | "audio" | "video" | "document") => {
                let block =
                    serde_json::to_value(delta).map_err(|e| error("delta", e.to_string()))?;
                self.content(block, out, cx)?;
            }
            (Step::Output(_), "image_annotation_delta") => {
                cx.report
                    .loss("annotations", "sources of an image are not carried");
            }
            (Step::Thought(_), "thought_summary") => {
                let summary = delta.content.into_iter().collect();
                let texts = steps::summary(summary, &Path::Root.key("delta"), &mut cx.report)?;
                for text in texts {
                    cx.hold(text.len())?;
                    self.track().reasoning(text, out);
                }
            }
            (Step::Thought(signature), "thought_signature") => {
                *signature = delta.signature.as_deref().and_then(signed);
            }
            (Step::Call(call), "thought_signature") => {
                let signature = delta.signature.as_deref().and_then(signed);
                match (&mut call.head.body, call.item) {
                    (ItemBody::ToolCall(head), None) => head.signature = signature,
                    _ => call.late = signature,
                }
            }
            (Step::Call(call), "arguments_delta") => {
                let json = match delta.arguments {
                    Some(Value::String(json)) => json.into(),
                    Some(json) => Bytes::from(json.to_string()),
                    None => Bytes::new(),
                };
                if !json.is_empty() {
                    let item = announce(call, self.track(), out);
                    self.track()
                        .tool_delta(item, ToolDelta::Arguments(json), out);
                }
            }
            (Step::Whole { arguments, .. }, "arguments_delta") => {
                let json = delta.arguments.as_ref().and_then(Value::as_str);
                let json = json.unwrap_or_default();
                cx.hold(json.len())?;
                arguments.push_str(json);
            }
            (Step::Whole { step, .. }, _) => {
                let fields =
                    serde_json::to_value(delta).map_err(|e| error("delta", e.to_string()))?;
                cx.hold(fields.to_string().len())?;
                let fields: Map<String, Value> = typed(fields, &Path::Root.key("delta"))?;
                step.extend(fields.into_iter().filter(|(key, _)| key != "type"));
            }
            (_, other) => cx.report.unknown(&format!("delta.type.{other}")),
        }
        self.steps.push((index, step));
        Ok(())
    }

    fn stop(&mut self, index: u64, out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let at = self.steps.iter().position(|(open, _)| *open == index);
        let at = at.ok_or_else(|| error("step.stop", "the step is not open"))?;
        match self.steps.swap_remove(at).1 {
            Step::Output(answer) => {
                for citation in answer.citations {
                    if let Some(citation) = place(self.track(), answer.first, citation, out) {
                        if citation.target.is_some() {
                            let reason = "the cited text is not in the step";
                            cx.report.loss("annotations.position", reason);
                        }
                        self.track().ground(citation, out);
                    }
                }
                if let Some(audio) = answer.audio {
                    let media = media::attachment(Media {
                        content_type: audio.mime.or_else(|| Some(media::ANY_AUDIO.into())),
                        source: Source::Inline(audio.data.into()),
                    });
                    let part = track::part(Content::Media(Box::new(media)));
                    let message = track::message(None, None, vec![part]);
                    self.track().item(message, out);
                }
                self.track().close(out);
            }
            Step::Thought(signature) => {
                let track = self.track();
                if signature.is_some() {
                    track.think(out);
                    let mut item = track::reasoning(None);
                    if let ItemBody::Reasoning(thought) = &mut item.body {
                        thought.encrypted = signature;
                    }
                    track.seal = Some(Box::new(item));
                }
                track.close(out);
            }
            Step::Call(mut call) => {
                let held = std::mem::take(&mut call.arguments);
                let waiting = call.item.is_none();
                let track = self.track();
                let item = announce(&mut call, track, out);
                if waiting {
                    track.tool_delta(item, ToolDelta::Arguments(held), out);
                }
                let snapshot = match call.late {
                    None => None,
                    Some(signature) => Some(late(call.head, signature)?),
                };
                self.track().done(item, snapshot, out);
            }
            Step::Whole {
                mut step,
                arguments,
            } => {
                if !arguments.is_empty() {
                    let arguments: Value = parse(arguments.as_bytes(), "arguments")?;
                    step.insert("arguments".into(), arguments);
                }
                let root = Path::Root;
                let at = root.key("step");
                let left = steps::decode(step.into(), &at, &mut self.hosted, &mut cx.report)?;
                if let Some((kind, _)) = left {
                    let reason = "hosted tool activity without an equivalent";
                    match kind.as_str() {
                        "processing_call" | "processing_result" | "tool_search_call"
                        | "tool_search_result" => cx.report.loss("steps", reason),
                        _ => cx.report.unknown(&format!("steps.{kind}")),
                    }
                }
            }
        }
        Ok(())
    }

    /// One complete block, as the start of a step or a delta carries it.
    fn content(&mut self, block: Value, out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let mut part = content::decode(block, &Path::Root.key("content"), &mut cx.report)?;
        let track = self.track();
        match part.body {
            Content::Text(text) => {
                cx.hold(text.len())?;
                // The citations of a block count from its own start.
                track.close_part(None, out);
                let first = track.passages.len();
                track.text(text, Vec::new(), out);
                for citation in std::mem::take(&mut part.citations) {
                    if let Some(citation) = place(track, first, citation, out) {
                        track.ground(citation, out);
                    }
                }
            }
            _ => track.item(track::message(None, None, vec![part]), out),
        }
        Ok(())
    }

    fn flush(&mut self, out: &mut Vec<EventBody>) {
        for item in std::mem::take(&mut self.hosted) {
            self.track().whole(item, out);
        }
    }

    fn complete(&mut self, out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let mut open: Vec<_> = self.steps.iter().map(|(index, _)| *index).collect();
        open.sort_unstable();
        for index in open {
            self.stop(index, out, cx)?;
        }
        self.flush(out);
        let mut body = std::mem::take(&mut self.interaction);
        // Steps are only repeated by some versions of the event.
        if self.streamed {
            body.remove("steps");
        }
        // The calls are no longer part of the document that asks for their results.
        if self.track().tools && body.get("status").is_some_and(|s| s == "requires_action") {
            body.insert("status".into(), "completed".into());
        }
        let output = cx.decode(body.into())?;
        track::finish(output, &mut self.tracks, out);
        Ok(())
    }
}

/// Deliver a citation of the text since `first`. Return it when that text has not arrived.
fn place(
    track: &mut Track,
    first: usize,
    citation: Citation,
    out: &mut Vec<EventBody>,
) -> Option<Citation> {
    let Some(target) = citation.target else {
        return Some(citation);
    };
    let passages = track.passages.get(first..).unwrap_or_default().iter();
    let passages = passages.map(|passage| Passage {
        place: passage.place,
        text: &passage.text,
    });
    let segment = Segment {
        start: usize::try_from(target.start).unwrap_or(usize::MAX),
        end: usize::try_from(target.end).unwrap_or(usize::MAX),
        place: None,
        quoted: None,
    };
    let targets = locate(&passages.collect::<Vec<_>>(), &segment);
    if targets.is_empty() {
        return Some(citation);
    }
    for (n, target) in targets {
        let at = track::at(&track.passages[first + n].at);
        let target = Some(target);
        track.cite(
            at,
            Citation {
                target,
                ..citation.clone()
            },
            out,
        );
    }
    None
}

fn signed(signature: &str) -> Option<Sealed> {
    (!signature.is_empty()).then(|| seal(Dialect::Gemini, signature.to_owned()))
}

/// Start the call. Later pieces of its arguments replace what the start held.
fn announce(call: &mut Call, track: &mut Track, out: &mut Vec<EventBody>) -> usize {
    if let Some(item) = call.item {
        return item;
    }
    let head = match &call.head.body {
        ItemBody::ToolCall(head) => track::tool_head(&call.head, head),
        _ => return 0,
    };
    *call.item.insert(track.tool(head, out))
}

fn late(head: Item, signature: Sealed) -> Result<Box<Item>> {
    let Item { id, body, .. } = head;
    let ItemBody::ToolCall(mut call) = body else {
        return Err(error("step", "the signature belongs to no call"));
    };
    call.signature = Some(signature);
    call.input = ToolInput::Arguments(Bytes::new());
    let mut item = wrap(ItemBody::ToolCall(call));
    item.id = id;
    Ok(Box::new(item))
}
