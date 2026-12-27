//! Framing of streamed bodies, independent of any protocol.
use bytes::{Bytes, BytesMut};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, Fuse},
};
use gyrcora_protocol::transport::{Body, ByteStream, Incoming, StreamError};
use std::{borrow::Cow, ops::Range};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    Sse,
    Lines,
}

/// Splits a body into complete records, which keep their terminators. The next
/// chunk is polled only once every buffered record has been taken.
pub struct Records {
    input: Fuse<ByteStream>,
    limit: usize,
    buffer: BytesMut,
    /// The buffer holds no record end before this offset.
    scanned: usize,
}

impl Records {
    /// A record longer than the limit fails the stream.
    pub fn new(body: Body, limit: usize) -> Self {
        let input = match body {
            Body::Complete(bytes) => stream::once(async { Ok(bytes) }).boxed(),
            Body::Stream(stream) => stream,
        };
        Self {
            input: input.fuse(),
            limit,
            buffer: BytesMut::new(),
            scanned: 0,
        }
    }

    pub async fn next(&mut self, framing: Framing) -> Result<Option<Bytes>, StreamError> {
        loop {
            let end = self.end(framing);
            if end.unwrap_or(self.buffer.len()) > self.limit {
                return Err(StreamError::Processing(
                    format!("stream record exceeds {} bytes", self.limit).into(),
                ));
            }
            if let Some(end) = end {
                self.scanned = 0;
                return Ok(Some(self.buffer.split_to(end).freeze()));
            }
            match self.input.try_next().await? {
                Some(bytes) => self.buffer.extend_from_slice(&bytes),
                // The last record may lack its terminator.
                None => return Ok(self.unread()),
            }
        }
    }

    /// The rest of the body in arbitrary chunks.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, StreamError> {
        match self.unread() {
            None => self.input.try_next().await,
            unread => Ok(unread),
        }
    }

    fn unread(&mut self) -> Option<Bytes> {
        self.scanned = 0;
        (!self.buffer.is_empty()).then(|| self.buffer.split().freeze())
    }

    fn end(&mut self, framing: Framing) -> Option<usize> {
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
}

/// One server-sent event.
pub struct Event {
    pub name: Option<String>,
    pub data: Bytes,
}

impl Event {
    /// None for a comment or another record without data.
    pub fn parse(record: &Bytes) -> Option<Self> {
        let (name, data) = payload(Framing::Sse, record);
        if data.is_empty() {
            return None;
        }
        Some(Self {
            name: name.map(Cow::into_owned),
            data: match data {
                Cow::Borrowed(data) => record.slice_ref(data),
                Cow::Owned(data) => data.into(),
            },
        })
    }
}

pub fn events(body: Body, limit: usize) -> Incoming<Event> {
    let records = Records::new(body, limit);
    Box::pin(stream::try_unfold(records, |mut records| async move {
        while let Some(record) = records.next(Framing::Sse).await? {
            if let Some(event) = Event::parse(&record) {
                return Ok(Some((event, records)));
            }
        }
        Ok(None)
    }))
}

pub async fn collect(body: Body, limit: usize) -> Result<Bytes, StreamError> {
    let oversized = || StreamError::Processing(format!("body exceeds {limit} bytes").into());
    let mut stream = match body {
        Body::Complete(bytes) if bytes.len() > limit => return Err(oversized()),
        Body::Complete(bytes) => return Ok(bytes),
        Body::Stream(stream) => stream,
    };
    let mut buffer = BytesMut::new();
    while let Some(bytes) = stream.try_next().await? {
        if bytes.len() > limit - buffer.len() {
            return Err(oversized());
        }
        buffer.extend_from_slice(&bytes);
    }
    Ok(buffer.freeze())
}

/// The event name and the joined data of a record.
pub fn payload(framing: Framing, record: &[u8]) -> (Option<Cow<'_, str>>, Cow<'_, [u8]>) {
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

pub fn field<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let value = line.strip_prefix(name)?.strip_prefix(b":")?;
    Some(value.trim_ascii())
}

/// Each line keeps its terminator.
pub fn lines(mut rest: &[u8]) -> impl Iterator<Item = &[u8]> {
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
