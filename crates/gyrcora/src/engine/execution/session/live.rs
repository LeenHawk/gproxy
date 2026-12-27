//! A Gemini Live connection whose first message names the model. The upstream
//! is opened when that message arrives. A refused one ends the connection,
//! since the protocol has no error message.
use super::{Outgoing, Session, copy, poll};
use crate::{
    Connect, Connection, Error, Route,
    api::invalid,
    config::Manager,
    engine::duplex::{Client, close, payload},
    transport::{Frame, Incoming, Socket, StreamError},
};
use futures_util::{SinkExt, sink, stream};
use tokio::{sync::mpsc, time::timeout_at};

pub(super) fn attach(session: Session, manager: Option<Manager>, connect: Connect) -> Connection {
    let (signals, receive) = mpsc::channel(1);
    let upload = Upload {
        session,
        manager,
        connect,
        native: None,
        signals,
    };
    let download = Download {
        signals: receive,
        native: None,
    };
    let incoming = stream::unfold(download, |mut download| async move {
        let item = download.next().await?;
        Some((item, download))
    });
    let outgoing = sink::unfold(upload, |mut upload, frame: Frame| async move {
        upload.send(frame).await.map(|()| upload)
    });
    Connection {
        target: None,
        subprotocol: None,
        socket: Socket {
            incoming: Box::pin(incoming),
            outgoing: Box::pin(outgoing),
        },
    }
}

enum Signal {
    Reply(Frame),
    Native(Incoming<Frame>),
}

struct Download {
    signals: mpsc::Receiver<Signal>,
    native: Option<Incoming<Frame>>,
}

impl Download {
    async fn next(&mut self) -> Option<Result<Frame, StreamError>> {
        loop {
            let native = self.native.is_some();
            let item = tokio::select! {
                biased;
                Some(signal) = self.signals.recv() => match signal {
                    Signal::Reply(frame) => Some(Ok(frame)),
                    Signal::Native(incoming) => {
                        self.native = Some(incoming);
                        continue;
                    }
                },
                item = poll(&mut self.native), if native => item,
                else => None,
            };
            if !matches!(item, Some(Ok(Frame::Data(_)))) {
                self.signals.close();
                self.native = None;
            }
            return item;
        }
    }
}

struct Upload {
    session: Session,
    manager: Option<Manager>,
    connect: Connect,
    native: Option<Outgoing>,
    signals: mpsc::Sender<Signal>,
}

impl Upload {
    async fn send(&mut self, frame: Frame) -> Result<(), StreamError> {
        if let Some(native) = &mut self.native {
            return native.send(frame).await;
        }
        let opened = match payload(&frame) {
            Some(bytes) => self.open(bytes).await,
            None => return self.signal(Signal::Reply(frame)).await,
        };
        match opened {
            Ok(Socket {
                incoming,
                mut outgoing,
            }) => {
                self.signal(Signal::Native(incoming)).await?;
                let sent = outgoing.send(frame).await;
                self.native = Some(outgoing);
                sent
            }
            Err(error) => self.signal(Signal::Reply(close(&error))).await,
        }
    }

    async fn signal(&mut self, signal: Signal) -> Result<(), StreamError> {
        let sent = self.signals.send(signal).await;
        sent.map_err(|_| StreamError::Cancelled)
    }

    async fn open(&mut self, bytes: &[u8]) -> Result<Socket, Error> {
        if bytes.len() > self.session.runtime.config.event_limit {
            return Err(invalid("setup", "exceeds the size limit"));
        }
        let event: Client =
            serde_json::from_slice(bytes).map_err(|_| invalid("event", "not a valid event"))?;
        let model = event.setup.and_then(|setup| setup.model);
        let model = model.as_deref().unwrap_or_default();
        let model = model.strip_prefix("models/").unwrap_or(model);
        if model.is_empty() {
            return Err(invalid("setup.model", "required"));
        }
        if let Some(manager) = &self.manager {
            self.session.runtime = manager.snapshot().runtime.clone();
        }
        let route = Route {
            model: Some(model.to_owned()),
            ..self.connect.route.clone()
        };
        let deadline = self.session.begin()?;
        let connect = copy(&route, &self.connect.handshake);
        let opened = self.session.open(connect, deadline.into_std());
        let opened = timeout_at(deadline, opened).await;
        Ok(opened.map_err(|_| Error::Limit)??.socket)
    }
}
