//! A single client generation can require several single-answer exchanges.
//! Each child has its own decoder. The client encoder and response ID live
//! across all children, including when the upstream changes its framing.
use super::{
    Context, Delivery, Options, Reader, Source, Upstream, collect, complete, deliver, encode,
    error, framing, headers_for, native, track,
};
use crate::ConversionError;
use futures_util::StreamExt;
use gpmux_ir::generation::{EventBody, Item, ItemBody, ModalityCount, Output, Usage, UsageMode};
use gpmux_protocol::{
    Dialect,
    transport::{Body, Incoming, Response, StreamError},
};
use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use std::collections::HashSet;

pub(in crate::generation) async fn translate(
    upstream: Dialect,
    client: Dialect,
    options: Options,
    count: u32,
    first: Response,
    rest: Incoming<Response>,
) -> Result<Response, ConversionError> {
    let mut headers = first.headers.clone();
    headers_for(&mut headers, options.stream, options.array);
    let status = first.status;
    let mut cx = Context::new(upstream, client, options);
    let reader = Reader::Group(Box::new(Group {
        next: Some(first),
        rest,
        decoder: None,
        total: count as usize,
        index: 0,
        events: Vec::new(),
        aggregate: Aggregate::default(),
    }));
    let body = if cx.options.stream {
        Body::Stream(deliver(Delivery {
            upstream: reader,
            encoder: encode::new(client)?,
            cx,
            events: Vec::new(),
            ended: false,
        }))
    } else {
        let output = collect(reader, &mut cx).await?;
        let body = complete(output, &mut cx)?;
        if matches!(&body, Body::Complete(bytes) if bytes.len() > cx.options.document_limit) {
            return Err(error("candidates", "aggregate exceeds document limit"));
        }
        body
    };
    Ok(Response {
        status,
        headers,
        body,
    })
}

pub(super) struct Group {
    next: Option<Response>,
    rest: Incoming<Response>,
    decoder: Option<Upstream>,
    index: usize,
    total: usize,
    events: Vec<EventBody>,
    aggregate: Aggregate,
}

fn invalid(reason: &'static str) -> StreamError {
    StreamError::Processing(Box::new(error("candidates", reason)))
}

impl Group {
    pub(super) async fn read(
        &mut self,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<bool, StreamError> {
        if self.index == self.total {
            return Ok(false);
        }
        if let Some(response) = self.next.take() {
            if response
                .headers
                .get(CONTENT_ENCODING)
                .is_some_and(|v| v != "identity")
            {
                return Err(invalid("compressed generation response"));
            }
            let mime = response
                .headers
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok());
            match framing::open(
                response.body,
                mime,
                cx.options.event_limit,
                cx.options.document_limit,
            )
            .await?
            {
                Source::Records(records) => {
                    self.decoder = Some(Upstream::new(records, cx.upstream).map_err(processing)?)
                }
                Source::Document(bytes) => {
                    let mut output = cx
                        .decode(native::parse(&bytes, "response").map_err(processing)?)
                        .map_err(processing)?;
                    cx.options
                        .tools
                        .restore_output(&mut output)
                        .map_err(processing)?;
                    track::finish(output, &mut Vec::new(), &mut self.events);
                }
            }
        }
        let reading = if let Some(decoder) = &mut self.decoder {
            decoder.read(&mut self.events, cx).await?
        } else {
            false
        };
        for event in self.events.drain(..) {
            self.aggregate.push(self.index, event, out)?;
        }
        // A buffered upstream can produce a whole candidate in one step.
        // Deliver it before waiting on another upstream connection.
        if reading || (!out.is_empty() && cx.options.stream) {
            return Ok(true);
        }
        self.decoder = None;
        self.aggregate.end(self.index)?;
        self.index += 1;
        // Always advance once at EOF, including after the last candidate.
        // This settles the finished exchange before the next permit is taken.
        self.next = self.rest.next().await.transpose()?;
        if self.next.is_some() != (self.index < self.total) {
            return Err(invalid("unexpected number of generation responses"));
        }
        if self.index == self.total {
            if let Some(usage) = self.aggregate.usage.take() {
                out.push(EventBody::Usage {
                    counts: Box::new(usage),
                    mode: UsageMode::Snapshot,
                });
            }
            let snapshot = std::mem::take(&mut self.aggregate.output);
            out.push(EventBody::Completed {
                snapshot: Some(Box::new(snapshot)),
            });
        }
        Ok(true)
    }
}
fn processing(e: ConversionError) -> StreamError {
    StreamError::Processing(Box::new(e))
}

#[derive(Default)]
struct Aggregate {
    output: Output,
    usage: Option<Usage>,
    latest: Option<Usage>,
    finished: bool,
    completed: bool,
    ids: HashSet<String>,
}

impl Aggregate {
    fn tool(&mut self, item: &mut Item) -> Result<(), StreamError> {
        if let ItemBody::ToolCall(call) = &mut item.body
            && let Some(id) = &mut call.call_id
            && !self.ids.insert(id.clone())
        {
            if call.signature.is_some() {
                return Err(invalid("duplicate signed tool ID"));
            }
            *id = super::super::id("call_");
            self.ids.insert(id.clone());
        }
        Ok(())
    }

    fn push(
        &mut self,
        index: usize,
        mut event: EventBody,
        out: &mut Vec<EventBody>,
    ) -> Result<(), StreamError> {
        match &mut event {
            EventBody::ItemStarted { at, item } => {
                self.tool(item)?;
                at.candidate = index;
            }
            EventBody::ItemDone { at, snapshot } => {
                if let Some(item) = snapshot {
                    self.tool(item)?;
                }
                at.candidate = index;
            }
            EventBody::ToolDelta { at, .. } => at.candidate = index,
            EventBody::PartStarted { at, .. }
            | EventBody::PartDone { at, .. }
            | EventBody::Delta { at, .. } => at.item.candidate = index,
            EventBody::CandidateDone { candidate, .. } => {
                if self.finished || *candidate != 0 {
                    return Err(invalid("expected one candidate per generation"));
                }
                self.finished = true;
                *candidate = index;
            }
            EventBody::Usage { counts, .. } => {
                self.latest = Some(*std::mem::take(counts));
                return Ok(());
            }
            EventBody::Completed { snapshot } => {
                let mut output = snapshot
                    .take()
                    .ok_or_else(|| invalid("missing final candidate"))?;
                if output.candidates.len() != 1 || self.completed {
                    return Err(invalid("expected one completed candidate per generation"));
                }
                output.candidates[0].index = index;
                self.output.candidates.append(&mut output.candidates);
                if index == 0 {
                    self.output.created_at = output.created_at;
                    self.output.service_tier = output.service_tier;
                } else if self.output.service_tier != output.service_tier {
                    self.output.service_tier = None;
                }
                self.completed = true;
                return Ok(());
            }
            EventBody::Failed(_) => return Err(invalid("a candidate failed")),
            EventBody::Started { .. } if index != 0 => return Ok(()),
            EventBody::Started { .. } | EventBody::Status(_) => {}
        }
        out.push(event);
        Ok(())
    }

    fn end(&mut self, index: usize) -> Result<(), StreamError> {
        if !self.finished || !self.completed {
            return Err(invalid("incomplete candidate"));
        }
        self.usage = match (index, self.usage.take(), self.latest.take()) {
            (0, _, usage) => usage,
            (_, Some(mut sum), Some(next)) => {
                merge_usage(&mut sum, next)?;
                Some(sum)
            }
            _ => None,
        };
        self.completed = false;
        self.finished = false;
        Ok(())
    }
}

fn plus(x: u64, y: u64) -> Result<u64, StreamError> {
    x.checked_add(y)
        .filter(|n| *n <= i64::MAX as u64)
        .ok_or_else(|| invalid("token total overflow"))
}
fn by_modality(sum: &mut Vec<ModalityCount>, next: &[ModalityCount]) -> Result<(), StreamError> {
    let mut overflow = false;
    sum.retain_mut(|n| {
        let Some(m) = next.iter().find(|m| n.modality == m.modality) else {
            return false;
        };
        match plus(n.tokens, m.tokens) {
            Ok(count) => n.tokens = count,
            Err(_) => overflow = true,
        }
        true
    });
    if overflow {
        return Err(invalid("token total overflow"));
    }
    Ok(())
}
fn merge_usage(sum: &mut Usage, next: Usage) -> Result<(), StreamError> {
    for (counter, value) in [
        (&mut sum.input, next.input),
        (&mut sum.output, next.output),
        (&mut sum.total, next.total),
        (&mut sum.cache_read, next.cache_read),
        (&mut sum.cache_write, next.cache_write),
        (&mut sum.reasoning, next.reasoning),
        (&mut sum.tool_input, next.tool_input),
        (&mut sum.accepted_prediction, next.accepted_prediction),
        (&mut sum.rejected_prediction, next.rejected_prediction),
    ] {
        *counter = counter.zip(value).map(|(a, b)| plus(a, b)).transpose()?;
    }
    by_modality(&mut sum.input_by_modality, &next.input_by_modality)?;
    by_modality(&mut sum.output_by_modality, &next.output_by_modality)
}
