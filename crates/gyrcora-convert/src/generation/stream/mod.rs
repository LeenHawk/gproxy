//! Convert responses when the upstream or the client uses a stream.
//!
//! Upstream records become IR events and client records one at a time, without
//! collecting the response. `track` documents the order of the events in between.
//! `fold` turns the events into a complete response, and `track::finish` expands one.
pub(crate) mod decode;
pub(crate) mod encode;
pub(super) mod fanout;
pub(crate) mod fold;
mod framing;
pub(crate) mod native;
pub(crate) mod order;
pub(crate) mod track;

use super::{
    Report, error, overflow, response,
    signatures::{Guard, protect},
};
use crate::ConversionError;
use bytes::Bytes;
use decode::Decode;
use encode::Encode;
use fold::Fold;
use framing::{Record, Records, Source};
use futures_util::stream;
use gyrcora_ir::generation::{EventBody, GenerationError, Output, Status};
use gyrcora_protocol::{
    Dialect,
    transport::{Body, ByteStream, Response, StreamError},
};
use http::{
    HeaderValue,
    header::{
        ACCEPT_RANGES, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, ETAG,
        TRANSFER_ENCODING,
    },
};
use native::Context;
use std::task::Poll;

#[derive(Clone)]
pub(crate) struct Options {
    /// The model name shown to the client.
    pub model: String,
    /// The client expects a stream.
    pub stream: bool,
    /// A Chat client asked for a final usage chunk.
    pub include_usage: bool,
    /// A Responses client asked for the ciphertext of reasoning.
    pub encrypted: bool,
    /// The response ID shown to the client.
    pub response_id: String,
    /// The largest upstream record, in bytes.
    pub event_limit: usize,
    /// The largest amount of output held in memory, in bytes.
    pub document_limit: usize,
    pub report: Report,
    pub replay: crate::state::Replay,
    pub tools: super::tools::Aliases,
    pub searchable: super::hosted::Searchable,
    pub array: bool,
    /// The client parses the answer as JSON.
    pub structured: bool,
    pub wires: super::Wires,
    /// Shown in whole Responses documents. The last one takes them.
    pub settings: super::settings::Settings,
}

/// Convert a successful response. Failures before the first record return an error,
/// later ones end a client stream with the protocol's error record.
pub(crate) async fn translate(
    upstream: Dialect,
    client: Dialect,
    response: Response,
    options: Options,
) -> Result<Response, ConversionError> {
    let Response {
        status,
        mut headers,
        body,
    } = response;
    if headers
        .get(CONTENT_ENCODING)
        .is_some_and(|v| v != "identity")
    {
        return Err(error(
            "content-encoding",
            "the upstream response is compressed",
        ));
    }
    let content_type = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let (event_limit, document_limit) = (options.event_limit, options.document_limit);
    let source = framing::open(body, content_type, event_limit, document_limit)
        .await
        .map_err(unreadable)?;

    let stream = options.stream;
    let array = options.array;
    let mut cx = Context::new(upstream, client, options);
    let body = match source {
        Source::Document(bytes) => {
            let mut output = cx.decode(native::parse(&bytes, "response")?)?;
            let tools = cx.options.tools.clone();
            tools.restore_output(&mut output, &mut cx.report);
            match stream {
                true => Body::Complete(expand(output, &mut cx)?),
                false => complete(output, &mut cx)?,
            }
        }
        Source::Records(records) => {
            let upstream = Upstream::new(records, cx.decoder()?);
            match stream {
                true => Body::Stream(deliver(Delivery {
                    upstream: Reader::Single(Box::new(upstream)),
                    encoder: cx.encoder()?,
                    guard: Guard::new(&cx),
                    sealed: Vec::new(),
                    cx,
                    events: Vec::new(),
                    ended: false,
                })),
                false => {
                    let output = collect(Reader::Single(Box::new(upstream)), &mut cx).await?;
                    complete(output, &mut cx)?
                }
            }
        }
    };

    headers_for(&mut headers, stream, array);
    Ok(Response {
        status,
        headers,
        body,
    })
}

/// A streaming Responses client reads the reason only from `response.failed`,
/// so a prompt refused for its length answers as a stream that failed at once.
pub(super) fn refuse(client: Dialect, response: Response, options: Options) -> Response {
    if client != Dialect::OpenAiResponses || !options.stream {
        return response;
    }
    let Body::Complete(bytes) = &response.body else {
        return response;
    };
    let failure = match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(mut body) if body["error"]["code"] == overflow::CODE => GenerationError {
            code: Some(overflow::CODE.into()),
            message: match body["error"]["message"].take() {
                serde_json::Value::String(message) => message,
                _ => return response,
            },
            parameter: None,
        },
        _ => return response,
    };
    let mut cx = Context::new(client, client, options);
    let Ok(mut encoder) = cx.encoder() else {
        return response;
    };
    let mut out = Vec::new();
    encoder.fail(&failure, &mut cx, &mut out);
    let mut headers = http::HeaderMap::new();
    headers_for(&mut headers, true, false);
    Response {
        status: http::StatusCode::OK,
        headers,
        body: Body::Complete(out.into()),
    }
}

fn complete(mut output: Output, cx: &mut Context) -> Result<Body, ConversionError> {
    protect(&mut output, cx.client, cx.upstream, &cx.options, &cx.report);
    let mut body = cx.encode(output)?;
    std::mem::take(&mut cx.options.settings).apply(&mut body);
    Ok(Body::Complete(body.to_string().into()))
}

/// Write a complete response as a stream.
fn expand(mut output: Output, cx: &mut Context) -> Result<Bytes, ConversionError> {
    let mut encoder = cx.encoder()?;
    let mut events = vec![EventBody::Started {
        id: output.id.take(),
        model: output.model.take(),
    }];
    track::finish(output, &mut Vec::new(), &mut events);
    let mut guard = Guard::new(cx);
    let mut sealed = Vec::new();
    let mut out = Vec::new();
    for event in events {
        guard.event(event, cx, &mut sealed)?;
        for event in sealed.drain(..) {
            encoder.event(event, cx, &mut out)?;
        }
    }
    Ok(out.into())
}

/// Read a stream to its end and return the complete response.
async fn collect(mut upstream: Reader, cx: &mut Context) -> Result<Output, ConversionError> {
    let mut fold = Fold::default();
    let mut events = Vec::new();
    let mut output = None;
    loop {
        let more = upstream.read(&mut events, cx).await.map_err(unreadable)?;
        for event in events.drain(..) {
            if let Some(complete) = fold.event(event, cx)? {
                output = Some(complete);
            }
        }
        if !more {
            return output.ok_or_else(|| error("stream", "the upstream stream was interrupted"));
        }
    }
}

struct Upstream {
    records: Records,
    decoder: Box<dyn Decode>,
    end: Option<End>,
    tools: super::tools::Restore,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Completed,
    Failed,
}

impl Upstream {
    fn new(records: Records, decoder: Box<dyn Decode>) -> Self {
        Self {
            records,
            decoder,
            end: None,
            tools: Default::default(),
        }
    }
    /// Decode one record. Reading continues past the terminal event so that the
    /// upstream call finishes normally. Return false at the end of the body.
    async fn read(
        &mut self,
        events: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<bool, StreamError> {
        let record = match self.records.next().await {
            Ok(record) => record,
            // The response is already complete.
            Err(StreamError::Upstream(_)) if self.end.is_some() => return Ok(false),
            Err(e) => return Err(e),
        };
        let more = record.is_some();
        let result = match (self.end, record) {
            (Some(End::Failed), _) => Ok(()),
            (Some(End::Completed), Some(Record::Data(data))) if data != "[DONE]" => {
                // A terminal response is authoritative. Only keepalives can follow.
                if serde_json::from_slice::<serde_json::Value>(&data)
                    .is_ok_and(|v| v["type"] == "keepalive")
                {
                    return Ok(true);
                }
                Err(error("stream", "content after the end of the response"))
            }
            (Some(End::Completed), _) => Ok(()),
            (None, Some(Record::Idle)) => {
                events.push(EventBody::Status(Status::InProgress));
                Ok(())
            }
            (None, Some(Record::Data(data))) if data != "[DONE]" => {
                self.decoder.event(&data, events, cx)
            }
            (None, _) => self.decoder.end(events, cx),
        };
        // Events before a failure still reach the client.
        let restored = self.tools.events(events, cx);
        result
            .and(restored)
            .map_err(|e| StreamError::Processing(Box::new(e)))?;
        self.end = self.end.or(match events.last() {
            Some(EventBody::Completed { .. }) => Some(End::Completed),
            Some(EventBody::Failed(_)) => Some(End::Failed),
            _ => None,
        });
        if !more && self.end.is_none() {
            let reason = "the stream ended without a terminal event";
            return Err(StreamError::Upstream(reason.into()));
        }
        Ok(more)
    }
}

enum Reader {
    Single(Box<Upstream>),
    Group(Box<fanout::Group>),
}
impl Reader {
    async fn read(
        &mut self,
        events: &mut Vec<EventBody>,
        cx: &mut Context,
    ) -> Result<bool, StreamError> {
        match self {
            Self::Single(one) => one.read(events, cx).await,
            Self::Group(many) => many.read(events, cx).await,
        }
    }
}

struct Delivery {
    upstream: Reader,
    encoder: Box<dyn Encode>,
    guard: Guard,
    cx: Context,
    /// Reused between records.
    events: Vec<EventBody>,
    sealed: Vec<EventBody>,
    /// The client has received a terminal record.
    ended: bool,
}

impl Delivery {
    /// Convert one record into `out`, which keeps the valid prefix on failure.
    async fn step(&mut self, out: &mut Vec<u8>) -> Result<bool, StreamError> {
        let read = self.upstream.read(&mut self.events, &mut self.cx).await;
        for event in self.events.drain(..) {
            self.guard
                .event(event, &mut self.cx, &mut self.sealed)
                .map_err(|e| StreamError::Processing(Box::new(e)))?;
            for event in self.sealed.drain(..) {
                let last = matches!(event, EventBody::Completed { .. } | EventBody::Failed(_));
                self.encoder
                    .event(event, &mut self.cx, out)
                    .map_err(|e| StreamError::Processing(Box::new(e)))?;
                self.ended |= last;
            }
        }
        read
    }
}

/// Upstream is polled only after the previous output has been taken. Dropping the
/// stream drops the upstream body with it.
fn deliver(delivery: Delivery) -> ByteStream {
    enum Next {
        Read(Box<Delivery>),
        Fail(StreamError),
        End,
    }
    Box::pin(stream::unfold(
        Next::Read(Box::new(delivery)),
        |next| async move {
            let mut delivery = match next {
                Next::Read(delivery) => delivery,
                Next::Fail(e) => {
                    // An HTTP server drops unflushed data when a body fails. Yield once
                    // so that the error record goes out first.
                    let mut yielded = false;
                    std::future::poll_fn(|task| {
                        if std::mem::replace(&mut yielded, true) {
                            return Poll::Ready(());
                        }
                        task.waker().wake_by_ref();
                        Poll::Pending
                    })
                    .await;
                    return Some((Err(e), Next::End));
                }
                Next::End => return None,
            };
            loop {
                let mut out = Vec::new();
                match delivery.step(&mut out).await {
                    Ok(true) if out.is_empty() => {}
                    Ok(true) => return Some((Ok(out.into()), Next::Read(delivery))),
                    Ok(false) if out.is_empty() => return None,
                    Ok(false) => return Some((Ok(out.into()), Next::End)),
                    Err(e) => {
                        if !delivery.ended {
                            let failure = describe(&e);
                            let Delivery { encoder, cx, .. } = &mut *delivery;
                            encoder.fail(&failure, cx, &mut out);
                        }
                        return Some((Ok(out.into()), Next::Fail(e)));
                    }
                }
            }
        },
    ))
}

/// Transport details stay in the logs.
fn describe(failure: &StreamError) -> GenerationError {
    GenerationError {
        code: None,
        message: match failure {
            StreamError::Processing(e) => e.to_string(),
            _ => "the upstream response was interrupted".into(),
        },
        parameter: None,
    }
}

/// Keep the field of a conversion error. Transport failures only have a reason.
fn unreadable(failure: StreamError) -> ConversionError {
    match failure {
        StreamError::Processing(e) => match e.downcast::<ConversionError>() {
            Ok(e) => *e,
            Err(e) => error("stream", e.to_string()),
        },
        StreamError::Upstream(reason) | StreamError::Client(reason) => error("stream", reason),
        StreamError::Cancelled => error("stream", "cancelled"),
    }
}

fn headers_for(headers: &mut http::HeaderMap, stream: bool, array: bool) {
    for name in [
        CONTENT_LENGTH,
        CONTENT_ENCODING,
        TRANSFER_ENCODING,
        ETAG,
        ACCEPT_RANGES,
    ] {
        headers.remove(name);
    }
    let content_type = match stream {
        true if !array => "text/event-stream; charset=utf-8",
        _ => "application/json",
    };
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    if stream {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
}
