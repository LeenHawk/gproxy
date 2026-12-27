//! Split an upstream body into JSON records without interpreting them.
use bytes::{Buf, Bytes, BytesMut};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, Fuse},
};
use gyrcora_protocol::transport::{Body, ByteStream, StreamError};

pub enum Source {
    /// One complete JSON document.
    Document(Bytes),
    Records(Records),
}

pub enum Record {
    Data(Bytes),
    /// An SSE comment, commonly used as a keepalive.
    Idle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Framing {
    Sse,
    Lines,
    /// GenerateContent streams without `alt=sse` are a single JSON array.
    Array,
}

/// Trust the declared stream types. Inspect the first byte of anything else,
/// because a JSON body can be either one document or an array of records.
pub async fn open(
    body: Body,
    content_type: Option<&str>,
    event_limit: usize,
    document_limit: usize,
) -> Result<Source, StreamError> {
    let input: ByteStream = match body {
        Body::Complete(bytes) => stream::once(async { Ok(bytes) }).boxed(),
        Body::Stream(stream) => stream,
    };
    let mut input = input.fuse();
    let mut buffer = BytesMut::new();
    let essence = content_type.and_then(|v| v.split(';').next());
    let framing = match essence.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("text/event-stream") => Some(Framing::Sse),
        Some(
            "application/x-ndjson"
            | "application/ndjson"
            | "application/jsonl"
            | "application/x-jsonlines",
        ) => Some(Framing::Lines),
        _ => loop {
            match buffer.iter().find(|b| !b.is_ascii_whitespace()) {
                Some(b'{') => break None,
                Some(b'[') => break Some(Framing::Array),
                Some(_) => break Some(Framing::Sse),
                None if buffer.len() > document_limit => {
                    return Err(too_large("response document", document_limit));
                }
                None => match input.try_next().await? {
                    Some(bytes) => buffer.extend_from_slice(&bytes),
                    None => return Err(StreamError::Upstream("empty response body".into())),
                },
            }
        },
    };
    if let Some(framing) = framing {
        return Ok(Source::Records(Records {
            input,
            framing,
            limit: event_limit,
            buffer,
            scanned: 0,
            data: None,
            array: Array::default(),
        }));
    }
    loop {
        if buffer.len() > document_limit {
            return Err(too_large("response document", document_limit));
        }
        match input.try_next().await? {
            Some(bytes) => buffer.extend_from_slice(&bytes),
            None => return Ok(Source::Document(buffer.freeze())),
        }
    }
}

pub struct Records {
    input: Fuse<ByteStream>,
    framing: Framing,
    limit: usize,
    buffer: BytesMut,
    /// Bytes before this offset need no second look.
    scanned: usize,
    /// Data lines of the SSE event being read.
    data: Option<Bytes>,
    array: Array,
}

#[derive(Default)]
struct Array {
    opened: bool,
    closed: bool,
    depth: usize,
    string: bool,
    escaped: bool,
}

impl Records {
    /// Upstream is polled only when the buffer holds no complete record.
    pub async fn next(&mut self) -> Result<Option<Record>, StreamError> {
        loop {
            let record = match self.framing {
                Framing::Sse => self.event(false),
                Framing::Lines => self
                    .line(false)
                    .map(|line| (!line.trim_ascii().is_empty()).then_some(Record::Data(line))),
                Framing::Array => self.element()?.map(|v| Some(Record::Data(v))),
            };
            match record {
                Some(Some(Record::Data(data))) if data.len() > self.limit => {
                    return Err(too_large("stream record", self.limit));
                }
                Some(Some(record)) => return Ok(Some(record)),
                Some(None) => continue,
                None => {}
            }
            if self.buffer.len() + self.data.as_ref().map_or(0, Bytes::len) > self.limit {
                return Err(too_large("stream record", self.limit));
            }
            match self.input.try_next().await? {
                Some(bytes) => self.buffer.extend_from_slice(&bytes),
                None => return self.last(),
            }
        }
    }

    /// The last record may lack its terminator. A partial one counts as a disconnect.
    fn last(&mut self) -> Result<Option<Record>, StreamError> {
        let data = match self.framing {
            Framing::Array if self.array.closed => return Ok(None),
            Framing::Array => return Err(StreamError::Upstream("truncated JSON array".into())),
            Framing::Lines => self.line(true),
            Framing::Sse => {
                while let Some(event) = self.event(true) {
                    if event.is_some() {
                        return Ok(event);
                    }
                }
                self.data.take()
            }
        };
        let Some(data) = data.filter(|d| !d.trim_ascii().is_empty()) else {
            return Ok(None);
        };
        if data != "[DONE]" && serde_json::from_slice::<serde::de::IgnoredAny>(&data).is_err() {
            return Err(StreamError::Upstream("truncated stream record".into()));
        }
        Ok(Some(Record::Data(data)))
    }

    /// `Some(None)` consumed a line that completes nothing.
    fn event(&mut self, end: bool) -> Option<Option<Record>> {
        let line = self.line(end)?;
        if line.is_empty() {
            return Some(
                self.data
                    .take()
                    .filter(|b| !b.trim_ascii().is_empty())
                    .map(Record::Data),
            );
        }
        if line.starts_with(b":") {
            return Some(Some(Record::Idle));
        }
        let line = match line.strip_prefix(b"\xef\xbb\xbf") {
            Some(rest) => line.slice_ref(rest),
            None => line,
        };
        if let Some(value) = line.strip_prefix(b"data:") {
            let value = line.slice_ref(value.strip_prefix(b" ").unwrap_or(value));
            self.data = Some(match self.data.take() {
                None => value,
                Some(previous) => [&previous[..], b"\n", &value[..]].concat().into(),
            });
        }
        Some(None)
    }

    /// Lines end with LF, CRLF or CR. At the end of input the remainder is a line too.
    fn line(&mut self, end: bool) -> Option<Bytes> {
        let found = self.buffer[self.scanned..]
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))
            .map(|n| n + self.scanned);
        let Some(at) = found else {
            self.scanned = self.buffer.len();
            if !end || self.buffer.is_empty() {
                return None;
            }
            self.scanned = 0;
            return Some(self.buffer.split().freeze());
        };
        let mut size = 1;
        if self.buffer[at] == b'\r' {
            match self.buffer.get(at + 1) {
                Some(b'\n') => size = 2,
                Some(_) => {}
                // The matching LF may be in the next chunk.
                None if !end => {
                    self.scanned = at;
                    return None;
                }
                None => {}
            }
        }
        self.scanned = 0;
        let line = self.buffer.split_to(at).freeze();
        self.buffer.advance(size);
        Some(line)
    }

    fn element(&mut self) -> Result<Option<Bytes>, StreamError> {
        let array = &mut self.array;
        if array.depth == 0 {
            // Skip separators between elements.
            while let Some(&byte) = self.buffer.first() {
                match byte {
                    b'{' if array.opened && !array.closed => break,
                    b'[' if !array.opened => array.opened = true,
                    b']' if array.opened && !array.closed => array.closed = true,
                    b',' if array.opened && !array.closed => {}
                    _ if byte.is_ascii_whitespace() => {}
                    _ => return Err(StreamError::Processing("malformed JSON array".into())),
                }
                self.buffer.advance(1);
            }
        }
        while let Some(&byte) = self.buffer.get(self.scanned) {
            self.scanned += 1;
            if array.escaped {
                array.escaped = false;
            } else if array.string {
                match byte {
                    b'\\' => array.escaped = true,
                    b'"' => array.string = false,
                    _ => {}
                }
            } else {
                match byte {
                    b'"' => array.string = true,
                    b'{' | b'[' => array.depth += 1,
                    b'}' | b']' => {
                        array.depth -= 1;
                        if array.depth == 0 {
                            let end = std::mem::take(&mut self.scanned);
                            return Ok(Some(self.buffer.split_to(end).freeze()));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }
}

fn too_large(what: &str, limit: usize) -> StreamError {
    StreamError::Processing(format!("{what} exceeds {limit} bytes").into())
}
