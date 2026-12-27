//! Claude blocks arrive one at a time. Adjacent text blocks belong to one message item.
use super::{
    Decode,
    track::{self, Track},
};
use crate::generation::stream::{
    error,
    native::{Context, Result, parse, value},
};
use bytes::Bytes;
use gyrcora_ir::generation::*;
use gyrcora_protocol::claude::{
    generate_content::ResponseContentBlock,
    stream::{ContentBlockDelta, StreamEvent},
};
use serde_json::{Map, Value, json};

pub struct Decoder {
    tracks: Vec<Track>,
    blocks: Vec<(i64, Block)>,
    /// Counts from `message_start`, overwritten by the cumulative ones that follow.
    usage: Map<String, Value>,
    stop: Map<String, Value>,
}

enum Block {
    Text {
        citations: Vec<Value>,
    },
    Thinking {
        signature: String,
    },
    Tool {
        item: usize,
        initial: String,
        empty: bool,
    },
    /// Mapped once complete, such as server tools and their results.
    Whole {
        block: Value,
        input: String,
    },
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            tracks: vec![Track::new(0)],
            blocks: Vec::new(),
            usage: Map::new(),
            stop: Map::new(),
        }
    }

    fn start(
        &mut self,
        index: i64,
        block: ResponseContentBlock,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let track = &mut self.tracks[0];
        let block = match block {
            ResponseContentBlock::Text(b) => {
                cx.unknown("content.text", &b.rest);
                track.close_part(None, out);
                track.text(b.text, Vec::new(), out);
                let mut citations = Vec::new();
                for citation in b.citations.flatten().into_iter().flatten() {
                    citations.push(value(&citation, "content.citations")?);
                }
                Block::Text { citations }
            }
            ResponseContentBlock::Thinking(b) => {
                track.close(out);
                track.reasoning(b.thinking, out);
                Block::Thinking {
                    signature: b.signature,
                }
            }
            ResponseContentBlock::ToolUse(b) => {
                let initial = match b.input.is_empty() {
                    true => String::new(),
                    false => Value::Object(b.input.clone()).to_string(),
                };
                let block = value(&ResponseContentBlock::ToolUse(b), "content.tool_use")?;
                let item = cx.decode_piece(block)?.into_iter().next();
                let item = item.ok_or_else(|| error("content.tool_use", "was not decoded"))?;
                Block::Tool {
                    item: track.tool(item, out),
                    initial,
                    empty: true,
                }
            }
            block => Block::Whole {
                block: value(&block, "content")?,
                input: String::new(),
            },
        };
        self.blocks.push((index, block));
        Ok(())
    }

    fn delta(
        &mut self,
        index: i64,
        delta: ContentBlockDelta,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<()> {
        let track = &mut self.tracks[0];
        let block = self.blocks.iter_mut().find(|(i, _)| *i == index);
        let Some((_, block)) = block else {
            return Err(error("content_block_delta", "the block is not open"));
        };
        match (block, delta) {
            (Block::Text { .. }, ContentBlockDelta::Text(d)) => {
                track.text(d.text, Vec::new(), out);
            }
            (Block::Text { citations }, ContentBlockDelta::Citations(d)) => {
                let citation = value(&d.citation, "citations_delta")?;
                cx.hold(citation.to_string().len())?;
                citations.push(citation);
            }
            (Block::Thinking { .. }, ContentBlockDelta::Thinking(d)) => {
                track.reasoning(d.thinking, out);
            }
            (Block::Thinking { signature }, ContentBlockDelta::Signature(d)) => {
                signature.push_str(&d.signature);
            }
            (Block::Tool { item, empty, .. }, ContentBlockDelta::InputJson(d)) => {
                *empty &= d.partial_json.is_empty();
                let delta = ToolDelta::Arguments(Bytes::from(d.partial_json));
                track.tool_delta(*item, delta, out);
            }
            (Block::Whole { input, .. }, ContentBlockDelta::InputJson(d)) => {
                cx.hold(d.partial_json.len())?;
                input.push_str(&d.partial_json);
            }
            (Block::Whole { block, .. }, ContentBlockDelta::Compaction(d)) => {
                if let Some(Some(content)) = d.content {
                    cx.hold(content.len())?;
                    match &mut block["content"] {
                        Value::String(all) => all.push_str(&content),
                        other => *other = content.into(),
                    }
                }
                if let Some(Some(encrypted)) = d.encrypted_content {
                    block["encrypted_content"] = encrypted.into();
                }
            }
            _ => return Err(error("content_block_delta", "does not match its block")),
        }
        Ok(())
    }

    fn close(&mut self, block: Block, out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let track = &mut self.tracks[0];
        match block {
            Block::Text { citations } => {
                if !citations.is_empty() {
                    let items = cx.decode_piece(json!({
                        "type": "text", "text": "", "citations": citations,
                    }))?;
                    // They count for the whole block.
                    let passage = track.passages.last().filter(|_| track.in_text());
                    let block = passage.map(|passage| {
                        let target = Span {
                            start: 0,
                            end: passage.characters,
                            unit: Unit::Character,
                        };
                        (track::at(&passage.at), target)
                    });
                    for citation in track::citations(items) {
                        match &block {
                            Some((at, target)) => {
                                let target = Some(*target);
                                let citation = Citation { target, ..citation };
                                track.cite(track::at(at), citation, out);
                            }
                            None => track.ground(citation, out),
                        }
                    }
                }
                track.close_part(None, out);
            }
            Block::Thinking { signature } => {
                if !signature.is_empty() {
                    let items = cx.decode_piece(json!({
                        "type": "thinking", "thinking": "", "signature": signature,
                    }))?;
                    track.think(out);
                    track.seal = track::signature(items);
                }
                track.close(out);
            }
            Block::Tool {
                item,
                initial,
                empty,
            } => {
                if empty {
                    track.tool_delta(item, ToolDelta::Arguments(Bytes::from(initial)), out);
                }
                track.done(item, None, out);
            }
            Block::Whole { mut block, input } => {
                if !input.is_empty() {
                    block["input"] = parse(input.as_bytes(), "content.input")?;
                }
                let id = block.get("tool_use_id").or_else(|| block.get("id"));
                let mut id = id.and_then(Value::as_str).map(str::to_owned);
                for item in cx.decode_piece(block)? {
                    track.piece(id.take(), item, out, cx)?;
                }
            }
        }
        Ok(())
    }
}

impl Decode for Decoder {
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()> {
        let event = match parse::<StreamEvent>(data, "message stream event") {
            Ok(event) => event,
            Err(e) => {
                #[derive(serde::Deserialize)]
                struct Named {
                    r#type: String,
                }
                // Anthropic may add event types. Known ones must match their declaration.
                return match serde_json::from_slice::<Named>(data) {
                    Ok(event) if !KNOWN.contains(&event.r#type.as_str()) => {
                        cx.report.unknown(&event.r#type);
                        Ok(())
                    }
                    _ => Err(e),
                };
            }
        };
        match event {
            StreamEvent::MessageStart(e) => {
                let message = e.message;
                cx.unknown("message", &message.rest);
                if let Value::Object(usage) = value(&message.usage, "message.usage")? {
                    self.usage = usage;
                }
                out.push(EventBody::Started {
                    id: Some(message.id),
                    model: Some(message.model),
                });
            }
            StreamEvent::ContentBlockStart(e) => self.start(e.index, e.content_block, out, cx)?,
            StreamEvent::ContentBlockDelta(e) => self.delta(e.index, e.delta, out, cx)?,
            StreamEvent::ContentBlockStop(e) => {
                let at = self.blocks.iter().position(|(i, _)| *i == e.index);
                let at = at.ok_or_else(|| error("content_block_stop", "the block is not open"))?;
                let (_, block) = self.blocks.remove(at);
                self.close(block, out, cx)?;
            }
            StreamEvent::MessageDelta(e) => {
                cx.unknown("message_delta.delta", &e.delta.rest);
                // Null means no new value and keeps the earlier one.
                overlay(&mut self.usage, value(&e.usage, "message_delta.usage")?);
                overlay(&mut self.stop, value(&e.delta, "message_delta.delta")?);
            }
            StreamEvent::MessageStop(_) => {
                if !self.stop.contains_key("stop_reason") {
                    return Err(error("message_stop", "no stop_reason was received"));
                }
                // The last block can miss its stop event when the output limit is hit.
                for (_, block) in std::mem::take(&mut self.blocks) {
                    self.close(block, out, cx)?;
                }
                let mut body = json!({
                    "id": "", "type": "message", "role": "assistant", "model": "",
                    "content": [], "stop_sequence": null, "usage": self.usage,
                });
                for (name, field) in std::mem::take(&mut self.stop) {
                    body[name] = field;
                }
                let output = cx.decode(body)?;
                track::finish(output, &mut self.tracks, out);
            }
            StreamEvent::Ping(_) => out.push(EventBody::Status(Status::InProgress)),
            StreamEvent::Error(e) => {
                self.tracks[0].release(out);
                out.push(EventBody::Failed(GenerationError {
                    code: value(&e.error.type_, "error.type")?
                        .as_str()
                        .map(str::to_owned),
                    message: e.error.message,
                    parameter: None,
                }));
            }
        }
        Ok(())
    }

    fn end(&mut self, out: &mut Vec<EventBody>, _: &mut Context) -> Result<()> {
        self.tracks[0].release(out);
        Ok(())
    }
}

const KNOWN: [&str; 8] = [
    "message_start",
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
    "message_delta",
    "message_stop",
    "ping",
    "error",
];

fn overlay(fields: &mut Map<String, Value>, update: Value) {
    if let Value::Object(update) = update {
        fields.extend(update.into_iter().filter(|(_, v)| !v.is_null()));
    }
}
