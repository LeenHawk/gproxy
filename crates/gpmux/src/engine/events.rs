//! Rewrite streamed SSE and NDJSON replies one complete record at a time.
//! Upstream is polled only once every buffered record has been delivered.
use crate::{
    Error,
    channel::Failure,
    observability::Format,
    rewrite::{Context, Direction, Facts, Unit},
    transport::{Body, ByteStream, Response, StreamError},
};
use bytes::{Bytes, BytesMut};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, Fuse},
};
use http::header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE};
use serde_json::Value;
use std::{borrow::Cow, ops::Range};

/// Apply response rules to a normalized reply, leaving it untouched if none can match.
/// The limit bounds one record. A longer record fails the stream.
pub fn rewrite_stream(
    response: &mut Response,
    context: Context,
    facts: Facts<'_>,
    limit: usize,
) -> Result<(), Error> {
    if let Some(framing) = framing(response, &context, &facts)? {
        install(
            response,
            context,
            &facts,
            limit,
            Some(framing),
            None,
            |_| {},
        );
    }
    Ok(())
}

/// Also hand over the context once the body has been read to a clean end.
/// A failed or abandoned stream drops it. A complete body without records to
/// rewrite finishes before this returns.
pub fn rewrite_stream_with(
    response: &mut Response,
    context: Context,
    facts: Facts<'_>,
    limit: usize,
    finish: impl FnOnce(Context) + Send + 'static,
) -> Result<(), Error> {
    let framing = framing(response, &context, &facts)?;
    if framing.is_none() && matches!(response.body, Body::Complete(_)) {
        finish(context);
    } else {
        install(response, context, &facts, limit, framing, None, finish);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Framing {
    Sse,
    Lines,
}

/// None if no record needs decoding.
fn framing(
    response: &Response,
    context: &Context,
    facts: &Facts<'_>,
) -> Result<Option<Framing>, Error> {
    let content_type = response.headers.get(CONTENT_TYPE);
    let framing = match Format::from_content_type(content_type.and_then(|v| v.to_str().ok())) {
        Format::Sse => Framing::Sse,
        Format::JsonLines => Framing::Lines,
        _ => return Ok(None),
    };
    if !context.needs_json(Direction::Response, &with_status(response, facts)) {
        return Ok(None);
    }
    if response.headers.contains_key(CONTENT_ENCODING) {
        return Err(Error::Upstream(Failure::InvalidResponse(
            "cannot rewrite a compressed event stream".into(),
        )));
    }
    Ok(Some(framing))
}

fn with_status<'a>(response: &Response, facts: &Facts<'a>) -> Facts<'a> {
    Facts {
        status: Some(response.status.as_u16()),
        ..*facts
    }
}

pub(super) struct Continuation {
    pub cache: std::sync::Arc<dyn crate::cache::Cache>,
    pub identity: crate::billing::Identity,
    pub credential: String,
    pub ttl: std::time::Duration,
}

/// Bind the first response ID before releasing its event. Without any edits
/// subsequent chunks go through untouched once the first ID is known.
pub(super) fn responses(
    response: &mut Response,
    context: Context,
    facts: Facts<'_>,
    limit: usize,
    owner: Continuation,
) -> Result<(), Error> {
    if response.headers.contains_key(CONTENT_ENCODING) {
        return Err(Error::Upstream(Failure::InvalidResponse(
            "compressed Responses stream".into(),
        )));
    }
    let edits = framing(response, &context, &facts)?;
    install(response, context, &facts, limit, edits, Some(owner), |_| {});
    Ok(())
}

fn install(
    response: &mut Response,
    mut context: Context,
    facts: &Facts<'_>,
    limit: usize,
    framing: Option<Framing>,
    owner: Option<Continuation>,
    finish: impl FnOnce(Context) + Send + 'static,
) {
    if framing.is_some() {
        context.retain(&with_status(response, facts));
        response.headers.remove(CONTENT_LENGTH);
    }
    let input = match std::mem::replace(&mut response.body, Body::Complete(Bytes::new())) {
        Body::Complete(bytes) => stream::once(async { Ok(bytes) }).boxed(),
        Body::Stream(stream) => stream,
    };
    let records = Records {
        input: input.fuse(),
        context,
        framing,
        owner,
        limit,
        buffer: BytesMut::new(),
        scanned: 0,
    };
    response.body = Body::Stream(Box::pin(stream::try_unfold(
        (records, finish),
        |(mut records, finish)| async move {
            let Some(bytes) = records.next().await? else {
                finish(records.context);
                return Ok(None);
            };
            Ok(Some((bytes, (records, finish))))
        },
    )));
}

struct Records {
    input: Fuse<ByteStream>,
    context: Context,
    owner: Option<Continuation>,
    framing: Option<Framing>,
    limit: usize,
    buffer: BytesMut,
    /// The buffer holds no record end before this offset.
    scanned: usize,
}

impl Records {
    async fn next(&mut self) -> Result<Option<Bytes>, StreamError> {
        let Some(framing) = self
            .framing
            .or_else(|| self.owner.as_ref().map(|_| Framing::Sse))
        else {
            if !self.buffer.is_empty() {
                return Ok(Some(self.buffer.split().freeze()));
            }
            return self.input.try_next().await;
        };
        loop {
            let end = self.record_end(framing);
            if end.unwrap_or(self.buffer.len()) > self.limit {
                return Err(StreamError::Processing(
                    format!("stream record exceeds {} bytes", self.limit).into(),
                ));
            }
            if let Some(end) = end {
                return self.take(end, framing).await.map(Some);
            }
            match self.input.try_next().await? {
                Some(bytes) => self.buffer.extend_from_slice(&bytes),
                None if self.buffer.is_empty() => return Ok(None),
                // The last record may lack its terminator.
                None => return self.take(self.buffer.len(), framing).await.map(Some),
            }
        }
    }

    fn record_end(&mut self, framing: Framing) -> Option<usize> {
        while let Some(found) = terminator(&self.buffer[self.scanned..]) {
            let (start, end) = (self.scanned + found.start, self.scanned + found.end);
            if self.buffer[start..] == *b"\r" {
                // The matching LF may be in the next chunk.
                self.scanned = start;
                return None;
            }
            self.scanned = end;
            let blank = start == 0 || matches!(self.buffer[start - 1], b'\r' | b'\n');
            if blank || framing == Framing::Lines {
                return Some(end);
            }
        }
        self.scanned = self.buffer.len();
        None
    }

    async fn take(&mut self, end: usize, framing: Framing) -> Result<Bytes, StreamError> {
        self.scanned = 0;
        let record = self.buffer.split_to(end).freeze();
        if self.owner.is_some() {
            #[derive(serde::Deserialize)]
            struct Envelope {
                response: Id,
            }
            #[derive(serde::Deserialize)]
            struct Id {
                id: String,
            }
            let (_, data) = payload(framing, &record);
            if let Ok(event) = serde_json::from_slice::<Envelope>(&data)
                && let Some(owner) = self.owner.take()
            {
                super::routing::bind(
                    &*owner.cache,
                    &owner.identity,
                    &crate::Resource::Response(event.response.id),
                    &owner.credential,
                    owner.ttl,
                )
                .await
                .map_err(|e| StreamError::Processing(Box::new(e)))?;
            }
        }
        if self.framing.is_none() {
            return Ok(record);
        }
        Ok(rewrite(&mut self.context, framing, &record).map_or(record, Bytes::from))
    }
}

/// None keeps the original bytes, including comments, `[DONE]` and other non-JSON data.
fn rewrite(context: &mut Context, framing: Framing, record: &[u8]) -> Option<Vec<u8>> {
    let (name, data) = payload(framing, record);
    let mut value: Value = serde_json::from_slice(&data).ok()?;
    let name = name.or_else(|| Some(value.get("type")?.as_str()?.to_owned().into()));
    let unit = Unit::Json {
        value: &mut value,
        event: name.as_deref(),
    };
    if !context.apply(Direction::Response, unit) {
        return None;
    }
    let mut value = Some(value);
    let mut output = Vec::with_capacity(record.len());
    for line in lines(record) {
        if framing == Framing::Sse && field(line, b"data").is_none() {
            output.extend_from_slice(line);
        } else if let Some(value) = value.take() {
            if framing == Framing::Sse {
                output.extend_from_slice(b"data: ");
            }
            output.extend_from_slice(value.to_string().as_bytes());
            output.extend_from_slice(&line[line.trim_ascii_end().len()..]);
        }
    }
    Some(output)
}

fn field<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let value = line.strip_prefix(name)?.strip_prefix(b":")?;
    Some(value.trim_ascii())
}

/// Each line keeps its terminator.
fn lines(mut rest: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let end = terminator(rest).map_or(rest.len(), |found| found.end);
        let (line, tail) = rest.split_at(end);
        rest = tail;
        (!line.is_empty()).then_some(line)
    })
}

/// The first LF, CRLF or CR.
fn terminator(bytes: &[u8]) -> Option<Range<usize>> {
    let start = bytes.iter().position(|b| matches!(b, b'\r' | b'\n'))?;
    let crlf = bytes[start..].starts_with(b"\r\n");
    Some(start..start + 1 + usize::from(crlf))
}

fn payload(framing: Framing, record: &[u8]) -> (Option<Cow<'_, str>>, Cow<'_, [u8]>) {
    let payload = |line| match framing {
        Framing::Sse => field(line, b"data"),
        Framing::Lines => Some(line),
    };
    let mut name = None;
    let mut data = Cow::Borrowed(&[][..]);
    for line in lines(record) {
        if let Some(part) = payload(line) {
            if data.is_empty() {
                data = part.into();
            } else {
                data.to_mut().push(b'\n');
                data.to_mut().extend_from_slice(part);
            }
        } else if let Some(event) = field(line, b"event") {
            name = std::str::from_utf8(event).ok().map(Cow::Borrowed);
        }
    }
    (name, data)
}
