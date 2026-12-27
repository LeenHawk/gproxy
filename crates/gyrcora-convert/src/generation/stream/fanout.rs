//! Each child has its own decoder and bounded, backpressured stream. The
//! shared encoder sees candidate indices assigned before dispatch.
use super::{
    Context, Delivery, Options, Reader, Source, Upstream, collect, complete, deliver, error,
    framing, headers_for, native, track, unreadable,
};
use crate::{
    ConversionError,
    generation::{CandidateJob, CandidateResponse, failure, signatures::Guard},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use gyrcora_ir::generation::{EventBody, Item, ItemBody, ModalityCount, Output, Usage, UsageMode};
use gyrcora_protocol::{
    Dialect,
    transport::{Body, Incoming, Response, StreamError},
};
use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use std::collections::{HashMap, HashSet};

const DUPLICATE: &str = "duplicate signed tool ID";

enum Part {
    Head(Response),
    Events(Vec<EventBody>, usize),
    Done,
}

type Parts = Incoming<(usize, Part)>;

pub(in crate::generation) async fn translate(
    upstream: Dialect,
    client: Dialect,
    options: Options,
    count: u32,
    jobs: impl Iterator<Item = CandidateJob> + Send + 'static,
    width: usize,
) -> Result<Response, ConversionError> {
    let mut cx = Context::new(upstream, client, options);
    let options = cx.options.clone();
    let mut parts = stream::iter(jobs.take(count as usize).enumerate())
        .map(move |(index, job)| {
            let child = Context::new(upstream, client, options.clone());
            lane(job, child).map(move |result| result.map(|part| (index, part)))
        })
        .flatten_unordered(width)
        .boxed();
    let Some((_, Part::Head(first))) = parts.try_next().await.map_err(unreadable)? else {
        return Err(error("candidates", "missing first response"));
    };
    if !first.status.is_success() {
        return Ok(failure(client, first));
    }
    let Response {
        status,
        mut headers,
        ..
    } = first;
    headers_for(&mut headers, cx.options.stream, cx.options.array);
    let reader = Reader::Group(Box::new(Group {
        parts,
        remaining: count,
        states: (0..count).map(|_| State::default()).collect(),
        aggregate: Aggregate::default(),
    }));
    let body = if cx.options.stream {
        Body::Stream(deliver(Delivery {
            upstream: reader,
            encoder: cx.encoder()?,
            guard: Guard::new(&cx),
            cx,
            events: Vec::new(),
            sealed: Vec::new(),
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

fn invalid(reason: &'static str) -> StreamError {
    processing(error("candidates", reason))
}
fn processing(e: ConversionError) -> StreamError {
    StreamError::Processing(Box::new(e))
}

/// The concurrency window includes waiting for headers, consuming the body
/// and settling the upstream cost. A slow body cannot block another decoder.
fn lane(job: CandidateJob, mut cx: Context) -> Incoming<Part> {
    stream::once(async move {
        let CandidateResponse {
            mut response,
            settle,
        } = job.await?;
        if !response.status.is_success() {
            return Ok(stream::once(async move { Ok(Part::Head(response)) }).boxed());
        }
        if response
            .headers
            .get(CONTENT_ENCODING)
            .is_some_and(|v| v != "identity")
        {
            return Err(invalid("compressed generation response"));
        }
        let mime = response.headers.get(CONTENT_TYPE).cloned();
        let body = std::mem::replace(&mut response.body, Body::Complete(Default::default()));
        let records = stream::once(async move {
            let source = framing::open(
                body,
                mime.as_ref().and_then(|v| v.to_str().ok()),
                cx.options.event_limit,
                cx.options.document_limit,
            )
            .await?;
            match source {
                Source::Document(bytes) => {
                    let mut output = cx
                        .decode(native::parse(&bytes, "response").map_err(processing)?)
                        .map_err(processing)?;
                    let tools = cx.options.tools.clone();
                    tools.restore_output(&mut output, &mut cx.report);
                    let mut events = Vec::new();
                    track::finish(output, &mut Vec::new(), &mut events);
                    Ok(
                        stream::once(async move { Ok(Part::Events(events, cx.take_held())) })
                            .boxed(),
                    )
                }
                Source::Records(records) => {
                    let decoder = Upstream::new(records, cx.decoder().map_err(processing)?);
                    Ok(
                        stream::try_unfold((decoder, cx), |(mut decoder, mut cx)| async move {
                            let mut events = Vec::new();
                            loop {
                                let more = decoder.read(&mut events, &mut cx).await?;
                                if !events.is_empty() {
                                    return Ok(Some((
                                        Part::Events(events, cx.take_held()),
                                        (decoder, cx),
                                    )));
                                }
                                if !more {
                                    return Ok(None);
                                }
                            }
                        })
                        .boxed(),
                    )
                }
            }
        })
        .try_flatten();
        let close = stream::once(async move {
            settle.await?;
            Ok(Part::Done)
        });
        Ok(stream::once(async move { Ok(Part::Head(response)) })
            .chain(records)
            .chain(close)
            .boxed())
    })
    .try_flatten()
    .boxed()
}

pub(super) struct Group {
    parts: Parts,
    remaining: u32,
    states: Vec<State>,
    aggregate: Aggregate,
}

impl Group {
    pub(super) async fn read(
        &mut self,
        out: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<bool, StreamError> {
        if self.remaining == 0 {
            return Ok(false);
        }
        let (index, part) = self
            .parts
            .try_next()
            .await?
            .ok_or_else(|| invalid("missing candidate"))?;
        let state = &mut self.states[index];
        match part {
            Part::Head(response) if !response.status.is_success() => {
                return Err(StreamError::Upstream(format!(
                    "candidate {index} returned {}",
                    response.status
                )));
            }
            Part::Head(_) => {}
            Part::Events(events, held) => {
                cx.hold(held).map_err(processing)?;
                for event in events {
                    self.aggregate.push(index, state, event, out)?
                }
            }
            Part::Done => {
                if !state.completed || !state.finished {
                    return Err(invalid("incomplete candidate"));
                }
                self.remaining -= 1;
                if self.remaining == 0 {
                    let mut states = self.states.drain(..);
                    let mut total = states.next().and_then(|s| s.latest);
                    for s in states {
                        if let (Some(sum), Some(next)) = (&mut total, s.latest) {
                            merge_usage(sum, next)?;
                        } else {
                            total = None;
                            break;
                        }
                    }
                    if let Some(counts) = total {
                        out.push(EventBody::Usage {
                            counts: Box::new(counts),
                            mode: UsageMode::Snapshot,
                        });
                    }
                    let mut result = std::mem::take(&mut self.aggregate.output);
                    result.candidates.sort_by_key(|c| c.index);
                    out.push(EventBody::Completed {
                        snapshot: Some(Box::new(result)),
                    });
                }
            }
        }
        Ok(true)
    }
}

#[derive(Default)]
struct State {
    latest: Option<Usage>,
    finished: bool,
    completed: bool,
}

#[derive(Default)]
struct Aggregate {
    output: Output,
    ids: HashSet<String>,
    /// Calls that are open, and whether their ID was replaced.
    open: HashMap<(usize, usize), bool>,
    started: bool,
}

impl Aggregate {
    /// Return whether the call has a new ID.
    fn tool(&mut self, item: &mut Item) -> Result<bool, StreamError> {
        if let ItemBody::ToolCall(call) = &mut item.body
            && let Some(id) = &mut call.call_id
            && !self.ids.insert(id.clone())
        {
            if call.signature.is_some() {
                return Err(invalid(DUPLICATE));
            }
            *id = super::super::id("call_");
            self.ids.insert(id.clone());
            return Ok(true);
        }
        Ok(false)
    }

    fn push(
        &mut self,
        index: usize,
        state: &mut State,
        mut event: EventBody,
        out: &mut Vec<EventBody>,
    ) -> Result<(), StreamError> {
        match &mut event {
            EventBody::ItemStarted { at, item } => {
                let renamed = self.tool(item)?;
                if matches!(item.body, ItemBody::ToolCall(_)) {
                    self.open.insert((index, at.item), renamed);
                }
                at.candidate = index;
            }
            EventBody::ItemDone { at, snapshot } => {
                let open = self.open.remove(&(index, at.item));
                match (open, snapshot) {
                    (None, Some(item)) => {
                        self.tool(item)?;
                    }
                    // Only the signature of a call that has started can still follow.
                    (Some(true), Some(item)) if matches!(&item.body, ItemBody::ToolCall(call) if call.signature.is_some()) =>
                    {
                        return Err(invalid(DUPLICATE));
                    }
                    _ => {}
                }
                at.candidate = index;
            }
            EventBody::ToolDelta { at, .. } => at.candidate = index,
            EventBody::PartStarted { at, .. }
            | EventBody::PartDone { at, .. }
            | EventBody::Delta { at, .. } => at.item.candidate = index,
            EventBody::CandidateDone { candidate, .. } => {
                if state.finished || *candidate != 0 {
                    return Err(invalid("expected one candidate per generation"));
                }
                state.finished = true;
                *candidate = index;
            }
            EventBody::Usage { counts, .. } => {
                state.latest = Some(*std::mem::take(counts));
                return Ok(());
            }
            EventBody::Completed { snapshot } => {
                let mut output = snapshot
                    .take()
                    .ok_or_else(|| invalid("missing final candidate"))?;
                if output.candidates.len() != 1 || state.completed {
                    return Err(invalid("expected one completed candidate per generation"));
                }
                output.candidates[0].index = index;
                if self.output.candidates.is_empty() {
                    self.output.service_tier = output.service_tier.take();
                } else if self.output.service_tier != output.service_tier {
                    self.output.service_tier = None;
                }
                self.output.candidates.append(&mut output.candidates);
                if index == 0 {
                    self.output.created_at = output.created_at;
                }
                state.completed = true;
                return Ok(());
            }
            EventBody::Failed(_) => return Err(invalid("a candidate failed")),
            EventBody::Started { .. } if self.started => return Ok(()),
            EventBody::Started { .. } => self.started = true,
            EventBody::Status(_) => {}
        }
        out.push(event);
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
