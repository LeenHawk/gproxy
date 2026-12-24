//! The live connection and reconnects read the same immutable pages. Publish
//! the page before advancing the cursor. A notification only wakes a reader,
//! so missed notifications, slow readers and disconnects cannot stop the job.
use super::{
    Archive, Job, Phase, State, conversation, interaction, load,
    records::{self, Records},
};
use crate::{
    Error, StateError,
    api::invalid,
    cache::Subscription,
    convert::codec,
    engine::routing,
    transport::{Body, Request, Response, StreamError},
};
use bytes::Bytes;
use futures_util::{TryStreamExt, stream};
use http::{
    HeaderMap, StatusCode,
    header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fmt::Write, time::Duration};
use tokio::time::{Instant, timeout, timeout_at};

const PAGE: &str = "background_page";
const BATCH: usize = 32 * 1024;
const LATENCY: Duration = Duration::from_millis(30);

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Progress {
    pages: usize,
    events: usize,
    bytes: usize,
}

#[derive(Serialize, Deserialize)]
struct Page {
    first: usize,
    events: Vec<Value>,
}

fn topic(records: &Records, id: &str) -> String {
    routing::key(&(PAGE, &records.owner, id))
}

pub(super) async fn wake(records: &Records, id: &str) {
    let _ = records.cache.publish(&topic(records, id), Vec::new()).await;
}

fn key(id: &str, n: usize) -> String {
    format!("{id}/{n}")
}

async fn read(records: &Records, id: &str, n: usize) -> Result<Page, Error> {
    records
        .get(PAGE, &key(id, n))
        .await?
        .map(|(page, _)| page)
        .ok_or(Error::State(StateError::Expired))
}

impl Progress {
    pub(super) async fn remove(self, records: &Records, id: &str) {
        // The job has already been removed. Unreachable pages also have a TTL.
        for n in 0..self.pages {
            let name = key(id, n);
            if let Ok(Some((_, stamp))) = records.get::<serde::de::IgnoredAny>(PAGE, &name).await {
                let _ = records.remove(PAGE, &name, &stamp).await;
            }
        }
    }
}

impl Job {
    pub(super) async fn announce(&mut self) -> Result<(), Error> {
        let event = if self.interaction {
            json!({"event_type":"interaction.created","interaction":self.state.body})
        } else {
            json!({"type":"response.created","response":self.state.body})
        };
        let size = event.to_string().len();
        self.append(&mut vec![event], size).await
    }

    async fn append(&mut self, batch: &mut Vec<Value>, size: usize) -> Result<(), Error> {
        if batch.is_empty() {
            return Ok(());
        }
        let log = self.state.journal.as_mut().ok_or(Error::Unavailable)?;
        let page = Page {
            first: log.events,
            events: std::mem::take(batch),
        };
        let bytes = log.bytes.saturating_add(size);
        if bytes > self.records.limit.saturating_mul(3) {
            return Err(Error::Limit);
        }
        // All pages must live at least until the job's own history expires.
        let mut records = self.records.clone();
        let remaining = self
            .state
            .deadline_ms
            .saturating_sub(super::now_ms())
            .max(0);
        records.ttl += Duration::from_millis(remaining as u64);
        records
            .put(PAGE, &key(&self.id, log.pages), None, &page)
            .await?;
        log.pages += 1;
        log.events += page.events.len();
        log.bytes = bytes;
        self.checkpoint().await?;
        wake(&self.records, &self.id).await;
        Ok(())
    }

    /// Drain the converted SSE independently of downstream demand. The
    /// existing whole-reply handlers commit the resulting turn and the normal
    /// delivery path settles it before the terminal event becomes visible.
    pub(super) async fn consume(
        &mut self,
        response: &mut Response,
        turn: Option<&interaction::Turn>,
        conversation: Option<&conversation::Turn>,
    ) -> Result<(), Error> {
        let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
        let mut events = codec::events(body, self.records.limit);
        let mut batch = Vec::new();
        let mut size = 0;
        let mut flush = Instant::now();
        let mut steps = interaction::Steps::new(self.records.limit);
        let mut terminal = None;
        loop {
            let next = async {
                events.try_next().await.map_err(|error| match error {
                    StreamError::Cancelled => Error::Cancelled,
                    StreamError::Client(reason) => Error::ClientTransport(reason),
                    StreamError::Upstream(reason) => {
                        Error::Upstream(crate::channel::Failure::Transport(reason))
                    }
                    StreamError::Processing(error) => match error
                        .downcast::<crate::convert::ConversionError>()
                    {
                        Ok(error) => Error::Reply(*error),
                        Err(_) => crate::api::invalid_response("stream", "invalid event framing"),
                    },
                })
            };
            let result = if batch.is_empty() {
                self.wait(next).await
            } else {
                match timeout_at(flush, next).await {
                    Ok(result) => result,
                    Err(_) => {
                        self.append(&mut batch, size).await?;
                        size = 0;
                        continue;
                    }
                }
            };
            let raw = match result {
                Ok(Some(raw)) => raw,
                end => {
                    self.append(&mut batch, size).await?;
                    end?;
                    break;
                }
            };
            if raw.data == "[DONE]" {
                continue;
            }
            if terminal.is_some() {
                return Err(crate::api::invalid_response(
                    "stream",
                    "unexpected event after completion",
                ));
            }
            let mut event: Value = serde_json::from_slice(&raw.data)
                .map_err(|_| crate::api::invalid_response("stream", "invalid event"))?;
            let name = event[if self.interaction {
                "event_type"
            } else {
                "type"
            }]
            .as_str()
            .ok_or_else(|| crate::api::invalid_response("stream", "missing event type"))?
            .to_owned();
            if let Some(turn) = turn {
                match name.as_str() {
                    "interaction.created" => continue,
                    "interaction.status_update" => {
                        event["interaction_id"] = self.id.as_str().into()
                    }
                    "step.start" | "step.delta" => {
                        steps.push(&name, event.clone(), raw.data.len())?
                    }
                    "interaction.completed" => {
                        let mut document = event["interaction"].take();
                        turn.identify(&mut document);
                        document["created"] = self.state.body["created"].clone();
                        document["steps"] =
                            steps.finish(document["status"] == "incomplete")?.into();
                        terminal = Some(document);
                        continue;
                    }
                    "error" => {
                        let mut document = self.state.body.clone();
                        document["status"] = "failed".into();
                        document["steps"] = steps.finish(true)?.into();
                        document["errors"] = json!([event["error"]]);
                        terminal = Some(document);
                        continue;
                    }
                    _ => {}
                }
            } else if name == "response.created" {
                continue;
            } else if let Some(body) = event.get_mut("response") {
                body["created_at"] = self.state.body["created_at"].clone();
                body["id"] = self.id.as_str().into();
                body["background"] = true.into();
                if let Some(turn) = conversation {
                    body["conversation"] = json!({"id":turn.id()});
                }
                if matches!(
                    name.as_str(),
                    "response.completed" | "response.failed" | "response.incomplete"
                ) {
                    terminal = Some(body.take());
                    continue;
                }
            }
            if batch.is_empty() {
                flush = Instant::now() + LATENCY;
            }
            size += raw.data.len();
            batch.push(event);
            if size >= BATCH || Instant::now() >= flush {
                self.append(&mut batch, size).await?;
                size = 0;
            }
        }
        let document = terminal.ok_or_else(|| {
            crate::api::invalid_response("stream", "stream ended before the final event")
        })?;
        *response = records::json(StatusCode::OK, &document)?;
        Ok(())
    }
}

pub(super) fn requested(request: &Request, interaction: bool) -> Result<Option<usize>, Error> {
    let key = if interaction {
        "last_event_id"
    } else {
        "starting_after"
    };
    let mut stream = false;
    let mut cursor = None;
    for (name, value) in
        form_urlencoded::parse(request.query.as_deref().unwrap_or_default().as_bytes())
    {
        match name.as_ref() {
            "stream" => {
                stream = value
                    .parse()
                    .map_err(|_| invalid("stream", "expected a boolean"))?
            }
            n if n == key => {
                cursor = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| invalid(key, "invalid event cursor"))?,
                )
            }
            _ => {}
        }
    }
    if !stream {
        if cursor.is_some() {
            return Err(invalid(key, "only a stream can be resumed"));
        }
        return Ok(None);
    }
    if cursor.is_none()
        && let Some(value) = request.headers.get("last-event-id")
    {
        cursor = Some(
            value
                .to_str()
                .ok()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| invalid(key, "invalid event cursor"))?,
        );
    }
    let first = match cursor {
        None => 0,
        Some(last) => last
            .checked_add(1)
            .ok_or_else(|| invalid(key, "invalid event cursor"))?,
    };
    Ok(Some(first))
}

/// Find the first page after the cursor without reading the entire prefix.
pub(super) async fn resume(
    records: &Records,
    id: &str,
    log: &Progress,
    first: usize,
    active: bool,
) -> Result<Response, Error> {
    if first > log.events + usize::from(!active) {
        let key = if interaction::issued(id) {
            "last_event_id"
        } else {
            "starting_after"
        };
        return Err(invalid(key, "unknown event"));
    }
    let mut page = if first >= log.events { log.pages } else { 0 };
    if first > 0 && first < log.events {
        let mut high = log.pages;
        while high > page + 1 {
            let mid = page + (high - page) / 2;
            if read(records, id, mid).await?.first <= first {
                page = mid
            } else {
                high = mid
            }
        }
    }
    Ok(follow(records.clone(), id.to_owned(), page, first))
}

struct Reader {
    records: Records,
    id: String,
    page: usize,
    next: usize,
    subscription: Option<Box<dyn Subscription>>,
    done: bool,
}

pub(super) fn follow(records: Records, id: String, page: usize, next: usize) -> Response {
    let reader = Reader {
        records,
        id,
        page,
        next,
        subscription: None,
        done: false,
    };
    let body = stream::try_unfold(reader, |mut reader| async move {
        reader
            .read()
            .await
            .map(|b| b.map(|b| (b, reader)))
            .map_err(|e| StreamError::Processing(Box::new(e)))
    });
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Response {
        status: StatusCode::OK,
        headers,
        body: Body::Stream(Box::pin(body)),
    }
}

impl Reader {
    async fn read(&mut self) -> Result<Option<Bytes>, Error> {
        if self.done {
            return Ok(None);
        }
        let gemini = interaction::issued(&self.id);
        loop {
            let (state, _) = load(&self.records, &self.id)
                .await?
                .ok_or(Error::State(StateError::Expired))?;
            let log = state
                .journal
                .as_ref()
                .ok_or(Error::State(StateError::Expired))?;
            if self.page < log.pages {
                let page = read(&self.records, &self.id, self.page).await?;
                let skip = self
                    .next
                    .checked_sub(page.first)
                    .filter(|&s| s < page.events.len())
                    .ok_or(Error::State(StateError::Expired))?;
                let mut output = String::new();
                for event in page.events.into_iter().skip(skip) {
                    emit(&mut output, event, self.next, gemini)?;
                    self.next += 1;
                }
                self.page += 1;
                return Ok(Some(output.into()));
            }
            if !state.active() {
                self.done = true;
                let mut output = String::new();
                if self.next == log.events {
                    let event = terminal(&self.records, &self.id, &state, gemini).await?;
                    emit(&mut output, event, self.next, gemini)?;
                }
                if gemini {
                    output.push_str("event: done\ndata: [DONE]\n\n")
                }
                return Ok((!output.is_empty()).then(|| output.into()));
            }
            let topic = topic(&self.records, &self.id);
            if self.subscription.is_none() {
                self.subscription = self.records.cache.subscribe(&topic).await.ok();
                if self.subscription.is_some() {
                    continue;
                }
            }
            if let Some(sub) = &mut self.subscription {
                if matches!(
                    timeout(Duration::from_secs(1), sub.recv()).await,
                    Ok(Err(_))
                ) {
                    self.subscription = None;
                    tokio::time::sleep(LATENCY).await;
                }
            } else {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
        }
    }
}

fn emit(out: &mut String, mut event: Value, n: usize, gemini: bool) -> Result<(), Error> {
    if gemini {
        event["event_id"] = n.to_string().into()
    } else {
        event["sequence_number"] = n.into()
    }
    let kind = event[if gemini { "event_type" } else { "type" }]
        .as_str()
        .ok_or(Error::Unavailable)?;
    writeln!(out, "id: {n}\nevent: {kind}\ndata: {event}\n").map_err(|_| Error::Unavailable)
}

async fn terminal(
    records: &Records,
    id: &str,
    state: &State,
    gemini: bool,
) -> Result<Value, Error> {
    let mut doc = if state.phase == Phase::Saved {
        if gemini {
            interaction::document(records, id).await?
        } else {
            let archive = Archive {
                records: records.clone(),
                local: None,
            };
            let Body::Complete(bytes) = archive.retrieve(id).await?.body else {
                return Err(Error::Unavailable);
            };
            serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)?
        }
    } else {
        let mut doc = state.body.clone();
        if !gemini && let Some(log) = &state.journal {
            log.restore(records, id, &mut doc).await?;
        }
        doc
    };
    if gemini {
        // Steps have already been sent incrementally.
        if let Some(fields) = doc.as_object_mut() {
            fields.remove("steps");
        }
        Ok(json!({"event_type":"interaction.completed","interaction":doc}))
    } else {
        let name = match doc["status"].as_str() {
            Some("completed") => "response.completed",
            Some("incomplete" | "cancelled") => "response.incomplete",
            _ => "response.failed",
        };
        Ok(json!({"type":name,"response":doc}))
    }
}

impl Progress {
    /// A failed worker has no completed history. Only reconstruct partial
    /// output on a read of that failure, never while producing normal deltas.
    pub(super) async fn restore(
        &self,
        records: &Records,
        id: &str,
        doc: &mut Value,
    ) -> Result<(), Error> {
        let gemini = interaction::issued(id);
        let mut steps = interaction::Steps::new(records.limit);
        let mut items = Vec::new();
        for n in 0..self.pages {
            for event in read(records, id, n).await?.events {
                if gemini {
                    if let Some(kind @ ("step.start" | "step.delta")) = event["event_type"].as_str()
                    {
                        steps.push(kind, event.clone(), 0)?;
                    }
                } else {
                    partial(&mut items, event);
                }
            }
        }
        if gemini {
            doc["steps"] = steps.finish(true)?.into();
        } else if !items.is_empty() {
            doc["output"] = items.into();
        }
        Ok(())
    }
}

fn partial(items: &mut Vec<Value>, mut event: Value) {
    let Some(index) = event["output_index"].as_u64().map(|i| i as usize) else {
        return;
    };
    if event["type"] == "response.output_item.added" && index == items.len() {
        let mut item = event["item"].take();
        if item["status"] == "in_progress" {
            item["status"] = "incomplete".into();
        }
        items.push(item);
        return;
    }
    let Some(item) = items.get_mut(index) else {
        return;
    };
    let index = event["content_index"].as_u64().unwrap_or(0) as usize;
    let delta = event["delta"].as_str().unwrap_or_default();
    let append = |v: &mut Value| {
        if let Value::String(s) = v {
            s.push_str(delta)
        }
    };
    match event["type"].as_str() {
        Some("response.output_item.done") => *item = event["item"].take(),
        Some("response.content_part.added") => {
            if let Some(parts) = item["content"].as_array_mut() {
                parts.push(event["part"].take());
            }
        }
        Some("response.content_part.done") => {
            if let Some(part) = item["content"].get_mut(index) {
                *part = event["part"].take();
            }
        }
        Some("response.output_text.delta" | "response.refusal.delta") => {
            let key = if event["type"] == "response.output_text.delta" {
                "text"
            } else {
                "refusal"
            };
            if let Some(part) = item["content"].get_mut(index) {
                append(&mut part[key]);
            }
        }
        Some("response.function_call_arguments.delta") => append(&mut item["arguments"]),
        Some("response.custom_tool_call_input.delta") => append(&mut item["input"]),
        _ => {}
    }
}
