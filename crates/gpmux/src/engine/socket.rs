//! Borrow the standard messages on both halves of a normalized socket.
//! The receiver owns completion, including a drop without a close frame.
use crate::{
    metering::{SocketMeter, SocketUsage},
    protocol::{Dialect, Operation},
    transport::{Frame, Message, Socket},
};
use futures_util::{SinkExt, stream::poll_fn};
use std::{future::ready, task::Poll};

/// The callback runs inline once per reported unit. It should only enqueue the report.
pub fn meter_socket(
    operation: Operation,
    socket: Socket,
    publish: impl FnMut(SocketUsage) + Send + 'static,
) -> Socket {
    let Some(meter) = SocketMeter::new(operation) else {
        return socket;
    };
    let requests = meter.requests();
    let mut watch = Watch {
        meter: Some(meter),
        publish,
    };
    let Socket {
        mut incoming,
        outgoing,
    } = socket;
    // Gemini hosts can deliver the JSON envelope as a binary message.
    let binary_json = operation.dialect() == Dialect::Gemini;
    let outgoing = outgoing.with(move |frame: Frame| {
        if let Some(bytes) = payload(&frame, binary_json) {
            requests.observe(bytes);
        }
        ready(Ok(frame))
    });
    let incoming = poll_fn(move |cx| {
        let next = incoming.as_mut().poll_next(cx);
        match &next {
            Poll::Ready(Some(Ok(Frame::Close(_)) | Err(_)) | None) => watch.finish(),
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(bytes) = payload(frame, binary_json) {
                    watch.observe(bytes);
                }
            }
            Poll::Pending => {}
        }
        next
    });
    Socket {
        incoming: Box::pin(incoming),
        outgoing: Box::pin(outgoing),
    }
}

fn payload(frame: &Frame, binary_json: bool) -> Option<&[u8]> {
    match frame {
        Frame::Data(Message::Text(text)) => Some(text.as_bytes()),
        Frame::Data(Message::Binary(bytes)) if binary_json => Some(bytes),
        _ => None,
    }
}

struct Watch<F: FnMut(SocketUsage)> {
    meter: Option<SocketMeter>,
    publish: F,
}

impl<F: FnMut(SocketUsage)> Watch<F> {
    fn observe(&mut self, bytes: &[u8]) {
        if let Some(meter) = &mut self.meter
            && let Some(report) = meter.observe(bytes)
        {
            (self.publish)(report);
        }
    }
    fn finish(&mut self) {
        if let Some(meter) = self.meter.take() {
            meter.finish(&mut self.publish);
        }
    }
}

impl<F: FnMut(SocketUsage)> Drop for Watch<F> {
    fn drop(&mut self) {
        self.finish();
    }
}
