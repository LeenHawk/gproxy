//! Couples the two halves of a converted socket without a task or a channel.
//!
//! Either half can move frames to the upstream, so an event of one side never
//! waits for a poll of the other one. The next client frame is accepted only
//! after the previous one was sent, which bounds every queue.
use super::pcm;
use crate::ConversionError;
use futures_util::{Sink, Stream, task::AtomicWaker};
use gyrcora_protocol::transport::{Close, Frame, Incoming, Message, Socket, StreamError};
use serde_json::Value;
use std::{
    collections::VecDeque,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Wake, Waker, ready},
};

/// A client that sends without reading is held back at this number of replies.
const REPLIES: usize = 64;

/// One conversation. Errors end the connection. A protocol that can refuse a
/// single event does so in its replies.
pub(super) trait Session: Send + 'static {
    /// Before anything was received from either side.
    fn open(&mut self, _: &mut Output) {}
    fn client(&mut self, event: &[u8], out: &mut Output) -> Result<(), ConversionError>;
    fn server(&mut self, event: &[u8], out: &mut Output) -> Result<(), ConversionError>;
    /// The upstream is about to close the connection.
    fn closing(&mut self, _: Option<&Close>, _: &mut Output) {}
    /// Asked once per conditional step. True lets it go.
    fn permit(&mut self) -> bool;
}

enum Step {
    Now(Frame),
    /// Waits for the session, and holds back all later steps.
    Permitted(Frame),
}

#[derive(Default)]
pub(super) struct Output {
    steps: VecDeque<Step>,
    replies: VecDeque<Frame>,
}

fn text(event: Value) -> Frame {
    Frame::Data(Message::Text(event.to_string()))
}

impl Output {
    pub fn send(&mut self, event: Value) {
        self.steps.push_back(Step::Now(text(event)));
    }

    pub fn send_permitted(&mut self, event: Value) {
        self.steps.push_back(Step::Permitted(text(event)));
    }

    pub fn reply(&mut self, event: Value) {
        self.replies.push_back(text(event));
    }

    /// End the session on both sides, for protocols without an error event.
    pub fn close(&mut self, code: u16, reason: &str) {
        let mut end = reason.len().min(120);
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        let close = |code, reason: &str| {
            Frame::Close(Some(Close {
                code,
                reason: reason.into(),
            }))
        };
        self.steps.clear();
        self.steps.push_back(Step::Now(close(1000, "")));
        self.replies.push_back(close(code, &reason[..end]));
    }
}

/// The upstream sink is polled by both halves, so its progress wakes both.
#[derive(Default)]
struct Wakers {
    reader: AtomicWaker,
    writer: AtomicWaker,
}

impl Wake for Wakers {
    fn wake(self: Arc<Self>) {
        self.reader.wake();
        self.writer.wake();
    }
}

struct Link {
    session: Box<dyn Session>,
    upstream: Pin<Box<dyn Sink<Frame, Error = StreamError> + Send>>,
    out: Output,
    unflushed: bool,
    /// The client got everything, and no more of its frames are accepted.
    ended: bool,
    failure: Option<StreamError>,
}

impl Link {
    fn flush(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        if self.unflushed {
            ready!(self.upstream.as_mut().poll_flush(cx))?;
            self.unflushed = false;
        }
        Poll::Ready(Ok(()))
    }

    fn drain(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        while let Some(step) = self.out.steps.front() {
            let conditional = matches!(step, Step::Permitted(_));
            ready!(self.upstream.as_mut().poll_ready(cx))?;
            if conditional && !self.session.permit() {
                // The awaited answer needs the earlier frames on the wire.
                ready!(self.flush(cx))?;
                return Poll::Pending;
            }
            if let Some(Step::Now(frame) | Step::Permitted(frame)) = self.out.steps.pop_front() {
                self.upstream.as_mut().start_send(frame)?;
                self.unflushed = true;
            }
        }
        Poll::Ready(Ok(()))
    }

    /// Progress for the reading half, which leaves a failure to the writer.
    fn advance(&mut self, cx: &mut Context<'_>) {
        if self.failure.is_some() {
            return;
        }
        let result = match self.drain(cx) {
            Poll::Ready(Ok(())) => self.flush(cx),
            other => other,
        };
        if let Poll::Ready(Err(error)) = result {
            self.out.steps.clear();
            self.failure = Some(error);
        }
    }

    fn check(&mut self) -> Result<(), StreamError> {
        match self.failure.take() {
            Some(error) => {
                self.failure = Some(StreamError::Cancelled);
                Err(error)
            }
            None if self.ended => Err(StreamError::Cancelled),
            None => Ok(()),
        }
    }
}

struct Shared {
    link: Mutex<Link>,
    wakers: Arc<Wakers>,
    /// Wakes both halves.
    waker: Waker,
    limit: usize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) fn connect(mut session: impl Session, socket: Socket, limit: usize) -> Socket {
    let mut out = Output::default();
    session.open(&mut out);
    let wakers = Arc::new(Wakers::default());
    let shared = Arc::new(Shared {
        link: Mutex::new(Link {
            session: Box::new(session),
            upstream: socket.outgoing,
            out,
            unflushed: false,
            ended: false,
            failure: None,
        }),
        waker: wakers.clone().into(),
        wakers,
        limit,
    });
    Socket {
        incoming: Box::pin(Reader {
            shared: shared.clone(),
            upstream: socket.incoming,
            finished: false,
        }),
        outgoing: Box::pin(Writer { shared }),
    }
}

fn payload(message: &Message) -> &[u8] {
    match message {
        Message::Text(text) => text.as_bytes(),
        Message::Binary(bytes) => bytes,
    }
}

struct Reader {
    shared: Arc<Shared>,
    upstream: Incoming<Frame>,
    /// Replies can remain after the last upstream frame.
    finished: bool,
}

impl Stream for Reader {
    type Item = Result<Frame, StreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let shared = self.shared.clone();
        shared.wakers.reader.register(cx.waker());
        loop {
            let mut link = shared.lock();
            link.advance(&mut Context::from_waker(&shared.waker));
            if let Some(frame) = link.out.replies.pop_front() {
                if matches!(frame, Frame::Close(_)) {
                    link.ended = true;
                    link.out.replies.clear();
                }
                drop(link);
                shared.wakers.writer.wake();
                return Poll::Ready(Some(Ok(frame)));
            }
            link.ended |= self.finished;
            let ended = link.ended;
            drop(link);
            if ended {
                shared.wakers.writer.wake();
                return Poll::Ready(None);
            }
            let item = ready!(self.upstream.as_mut().poll_next(cx));
            let mut link = shared.lock();
            let Link { session, out, .. } = &mut *link;
            let result = match item {
                Some(Ok(Frame::Data(message))) => session
                    .server(payload(&message), out)
                    .map_err(|error| StreamError::Processing(Box::new(error))),
                Some(Ok(Frame::Close(close))) => {
                    session.closing(close.as_ref(), out);
                    out.replies.push_back(Frame::Close(close));
                    Ok(())
                }
                Some(Err(error)) => Err(error),
                None => {
                    self.finished = true;
                    Ok(())
                }
            };
            link.ended |= result.is_err();
            drop(link);
            shared.wakers.writer.wake();
            if let Err(error) = result {
                return Poll::Ready(Some(Err(error)));
            }
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.lock().ended = true;
        self.shared.wakers.writer.wake();
    }
}

struct Writer {
    shared: Arc<Shared>,
}

impl Writer {
    fn poll(
        &self,
        cx: &Context<'_>,
        step: impl FnOnce(&mut Link, &mut Context<'_>) -> Poll<Result<(), StreamError>>,
    ) -> Poll<Result<(), StreamError>> {
        self.shared.wakers.writer.register(cx.waker());
        let mut link = self.shared.lock();
        link.check()?;
        let cx = &mut Context::from_waker(&self.shared.waker);
        ready!(link.drain(cx))?;
        step(&mut link, cx)
    }
}

impl Sink<Frame> for Writer {
    type Error = StreamError;

    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        self.poll(cx, |link, _| {
            if link.out.replies.len() < REPLIES {
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        })
    }

    fn start_send(self: Pin<&mut Self>, frame: Frame) -> Result<(), StreamError> {
        let mut link = self.shared.lock();
        link.check()?;
        let Link { session, out, .. } = &mut *link;
        let result = match frame {
            Frame::Data(message) if payload(&message).len() > self.shared.limit => {
                Err(pcm::oversized("event"))
            }
            Frame::Data(message) => session.client(payload(&message), out),
            close => {
                out.steps.push_back(Step::Now(close));
                Ok(())
            }
        };
        drop(link);
        self.shared.wakers.reader.wake();
        result.map_err(|error| StreamError::Processing(Box::new(error)))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        self.poll(cx, Link::flush)
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        // Nobody is left to receive what the held steps would lead to.
        self.shared.lock().out.steps.clear();
        self.poll(cx, |link, cx| link.upstream.as_mut().poll_close(cx))
    }
}

/// Decoded text of a frame that nobody reads twice.
pub(super) fn parse<'a, T: serde::Deserialize<'a>>(event: &'a [u8]) -> Result<T, ConversionError> {
    serde_json::from_slice(event)
        .map_err(|cause| crate::family::error("event", format!("not a valid event: {cause}")))
}
