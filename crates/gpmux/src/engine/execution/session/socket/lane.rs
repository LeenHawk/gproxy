//! One stream of a Responses connection. Its events are handled in order, so a
//! slow handshake or a full upstream only holds back this lane.
use super::{
    CLOSING, Name, Shared,
    event::{Event, Kind, State, failure, refusal, unknown_response},
};
use crate::{
    Connection, Error, Resource, StateError,
    api::invalid,
    engine::{
        duplex::payload,
        execution::{
            Session, conversation,
            history::Holder,
            responses_files,
            session::{Outgoing, Verified, copy, poll},
        },
        routing::{references, verify},
    },
    resource,
    transport::{Close, Frame, Incoming},
};
use futures_util::{FutureExt, SinkExt};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{OwnedSemaphorePermit, mpsc},
    time::{timeout, timeout_at},
};

pub(super) struct Command {
    pub frame: Frame,
    pub event: Event,
    pub _budget: OwnedSemaphorePermit,
}

/// An upstream connection with the target it was authorized for.
pub(super) struct Link {
    pub incoming: Incoming<Frame>,
    upstream: Upstream,
}

struct Upstream {
    outgoing: Outgoing,
    credential: String,
    product: Option<String>,
    native: Option<String>,
    /// Set once the configuration of this connection was replaced.
    retired: Arc<AtomicBool>,
}

impl Link {
    pub fn new(opened: Connection, session: &Session, verified: &Verified) -> Option<Self> {
        let target = opened.target?;
        let retired = session.runtime.signal(&verified.caller.identity).clone();
        Some(Self {
            incoming: opened.socket.incoming,
            upstream: Upstream {
                outgoing: opened.socket.outgoing,
                credential: target.credential_id,
                product: None,
                native: target.model,
                retired,
            },
        })
    }
}

impl Upstream {
    fn serves(&self, model: &str) -> bool {
        let same = |own: &Option<String>| own.as_deref() == Some(model);
        (same(&self.product) || same(&self.native)) && !self.is_retired()
    }

    fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }
}

enum Signal {
    Link(Incoming<Frame>),
    /// The upstream takes no more events.
    Broken,
    /// The lane gets no more events.
    End,
}

/// Returns once the client has closed the lane and nothing is running, or at
/// once if it closes the whole connection.
pub(super) async fn run(
    shared: Arc<Shared>,
    name: Name,
    state: Arc<State>,
    commands: mpsc::Receiver<Command>,
    output: mpsc::Sender<Frame>,
    link: Option<Link>,
) {
    let (signals, receive) = mpsc::channel(4);
    let mut download = Download {
        name: name.clone(),
        state: state.clone(),
        signals: receive,
        native: None,
        output: output.clone(),
    };
    let mut upload = Upload {
        native: None,
        bridged: None,
        side: Side::Bridge,
        name,
        state,
        output,
        signals,
        shared: shared.clone(),
    };
    if let Some(Link {
        incoming,
        mut upstream,
    }) = link
    {
        upload.state.connected();
        upstream.product = shared.connect.route.model.clone();
        (download.native, upload.native) = (Some(incoming), Some(upstream));
        upload.side = Side::Native;
    }
    let mut closing = shared.closing.subscribe();
    {
        let work = async {
            upload.serve(commands).await;
            let _ = upload.signals.send(Signal::End).await;
            // Kept open until the running responses have ended.
        };
        tokio::select! {
            biased;
            _ = closing.wait_for(|closing| *closing) => {}
            _ = async { tokio::join!(work, download.run()) } => {}
        }
    }
    if let Some(native) = &mut upload.native {
        let _ = timeout(CLOSING / 2, native.outgoing.send(Frame::Close(None))).await;
    }
}

struct Download {
    name: Name,
    state: Arc<State>,
    signals: mpsc::Receiver<Signal>,
    native: Option<Incoming<Frame>>,
    output: mpsc::Sender<Frame>,
}

impl Download {
    async fn run(&mut self) {
        let mut last = false;
        while !(last && (self.native.is_none() || !self.state.is_running())) {
            let frame = tokio::select! {
                biased;
                Some(signal) = self.signals.recv() => match signal {
                    Signal::Link(incoming) => {
                        self.native = Some(incoming);
                        continue;
                    }
                    Signal::Broken => None,
                    Signal::End => {
                        last = true;
                        continue;
                    }
                },
                item = poll(&mut self.native), if self.native.is_some() => match item {
                    Some(Ok(frame @ Frame::Data(_))) => Some(frame),
                    Some(Ok(Frame::Close(reason))) => {
                        self.disconnected(reason).await;
                        continue;
                    }
                    Some(Err(error)) => {
                        tracing::debug!(%error, "upstream connection failed");
                        None
                    }
                    None => None,
                },
            };
            match frame {
                Some(frame) => {
                    let frame = self.state.observe(frame, self.name.as_deref());
                    let _ = self.output.send(frame).await;
                }
                None => self.disconnected(None).await,
            }
        }
    }

    /// Only the responses of this lane are lost. The next request can open
    /// another upstream connection.
    async fn disconnected(&mut self, close: Option<Close>) {
        self.native = None;
        let message = close.map(|close| close.reason);
        let message = message
            .filter(|reason| !reason.is_empty())
            .unwrap_or_else(|| "the upstream ended the response early".into());
        for _ in 0..self.state.disconnected() {
            let name = self.name.as_deref();
            let frame = failure(name, 502, "server_error", "upstream_disconnected", &message);
            let _ = self.output.send(frame).await;
        }
    }
}

struct Upload {
    shared: Arc<Shared>,
    name: Name,
    state: Arc<State>,
    native: Option<Upstream>,
    /// The model of the last request that needed the bridge.
    bridged: Option<String>,
    /// Where the last request went. The bridge can still be at work for this
    /// stream if the lane is new.
    side: Side,
    output: mpsc::Sender<Frame>,
    signals: mpsc::Sender<Signal>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Native,
    /// With a connection that was opened for this request.
    Opened,
    Bridge,
}

enum Refused {
    Error(Error),
    /// Another upstream would have to run beside the current one.
    Busy,
    /// The audio of this stream would be lost with its upstream connection.
    Buffered,
    Unknown,
}

impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl Upload {
    async fn serve(&mut self, mut commands: mpsc::Receiver<Command>) {
        loop {
            tokio::select! {
                biased;
                () = self.state.ended.notified(), if self.native.is_some() => {
                    if !self.state.is_alive() {
                        self.native = None;
                    }
                }
                command = commands.recv() => {
                    let Some(command) = command else {
                        return;
                    };
                    self.state.work(true);
                    self.handle(command).await;
                    self.state.work(false);
                }
            }
        }
    }

    async fn handle(&mut self, command: Command) {
        let Command { frame, event, .. } = command;
        if !self.state.is_alive() {
            self.native = None;
        }
        let bytes = payload(&frame).unwrap_or_default();
        let side = match event.kind {
            Kind::Create => self.create(&event, bytes).await,
            Kind::Buffer => self.buffer().await,
            Kind::Control => self.control(&event),
        };
        let bridge = &self.shared.bridge;
        let refused = match side {
            Ok(Side::Bridge) => return bridge.send(frame).await,
            Ok(side) => {
                // An upstream does not know the buffers of the gateway.
                let expanded = if event.refers
                    && (side == Side::Opened || bridge.status(&self.name).await.buffered)
                {
                    bridge.expand(&self.name, frame).await
                } else {
                    Some((frame, Vec::new()))
                };
                if let Some((frame, audio)) = expanded {
                    self.forward(&event, frame, audio).await;
                }
                return;
            }
            Err(refused) => refused,
        };
        let name = self.name.as_deref();
        let answer = match refused {
            Refused::Error(error) => refusal(name, &error),
            Refused::Busy => failure(
                name,
                409,
                "invalid_request_error",
                "response_in_progress",
                "the running response of this stream has to end first",
            ),
            Refused::Buffered => failure(
                name,
                409,
                "invalid_request_error",
                "buffers_in_use",
                "the upstream of this stream has buffered audio that has to be used or deleted first",
            ),
            Refused::Unknown => unknown_response(&frame, name),
        };
        let _ = self.output.send(answer).await;
    }

    async fn forward(&mut self, event: &Event, frame: Frame, audio: Vec<OwnedSemaphorePermit>) {
        let Some(native) = &mut self.native else {
            return;
        };
        let bytes = payload(&frame).unwrap_or_default();
        self.state.sent(event, bytes, audio);
        if native.outgoing.send(frame).await.is_err() {
            self.native = None;
            let _ = self.signals.send(Signal::Broken).await;
        }
    }

    /// All buffers of a stream are in one place. Those of the bridge can be used
    /// with every upstream, so it has them unless the last request was native.
    async fn buffer(&mut self) -> Result<Side, Refused> {
        let native = self.holds_buffers()
            || self.is_connected()
                && self.side == Side::Native
                && !self.shared.bridge.status(&self.name).await.buffered;
        if !native {
            Ok(Side::Bridge)
        } else if self.state.takes_buffers() {
            Ok(Side::Native)
        } else {
            Err(Error::Limit.into())
        }
    }

    /// Whether the current upstream has audio that can still be used.
    fn holds_buffers(&self) -> bool {
        self.is_connected() && self.state.has_buffers()
    }

    fn is_connected(&self) -> bool {
        self.native.as_ref().is_some_and(|n| !n.is_retired())
    }

    /// The events of two upstreams would mix in one stream.
    async fn leave_bridge(&mut self) -> Result<(), Refused> {
        if self.side == Side::Bridge && self.shared.bridge.status(&self.name).await.running {
            return Err(Refused::Busy);
        }
        Ok(())
    }

    fn control(&self, event: &Event) -> Result<Side, Refused> {
        let Some(id) = &event.response else {
            return match (&self.native, &self.bridged) {
                (Some(_), _) => Ok(Side::Native),
                (None, Some(_)) => Ok(Side::Bridge),
                (None, None) => Err(invalid("type", "expected response.create").into()),
            };
        };
        if self.native.is_some() && self.state.issued(id) {
            Ok(Side::Native)
        } else if self.shared.bridged(|bridged| bridged.issued(id)) {
            Ok(Side::Bridge)
        } else {
            // Its connection ended while this event was waiting.
            Err(Refused::Unknown)
        }
    }

    /// The model given with the handshake holds for every lane.
    fn model<'a>(&'a self, event: &'a Event) -> Result<&'a str, Error> {
        let Some(only) = self.shared.connect.route.model.as_deref() else {
            let model = event.model.as_deref();
            return model.ok_or_else(|| invalid("model", "required"));
        };
        match event.model.as_deref() {
            None => Ok(only),
            Some(model) if model == only => Ok(only),
            model if model == self.shared.native.as_deref() => Ok(only),
            _ => Err(Error::Forbidden),
        }
    }

    async fn create(&mut self, event: &Event, bytes: &[u8]) -> Result<Side, Refused> {
        let deadline = self.shared.session().begin()?;
        let side = timeout_at(deadline, self.choose(event, bytes, deadline.into_std()))
            .await
            .map_err(|_| Error::Limit)??;
        self.side = match side {
            Side::Bridge => Side::Bridge,
            Side::Native | Side::Opened => Side::Native,
        };
        Ok(side)
    }

    /// Whoever has the previous response continues it. Otherwise the model and
    /// the resources of the request decide.
    async fn choose(
        &mut self,
        event: &Event,
        bytes: &[u8],
        deadline: std::time::Instant,
    ) -> Result<Side, Refused> {
        let model = self.model(event)?.to_owned();
        let session = self.shared.session();
        if self.native.is_none() && bytes.len() > session.runtime.config.document_limit {
            return Err(invalid("input", "exceeds the size limit").into());
        }
        let native = self.native.as_ref();
        let native = native.filter(|native| native.serves(&model));
        let mut native = native.map(|native| native.credential.clone());
        // No upstream knows a conversation or a response of the gateway.
        let mut local = false;
        let mut held = Vec::new();
        for resource in references(bytes)? {
            match resource {
                Resource::Conversation(id) if conversation::issued(&id) => local = true,
                resource => held.push(resource),
            }
        }
        responses_files(bytes, &mut held)?;
        if let Some(id) = &event.previous {
            if native.is_some() && !local && self.state.issued(id) {
                self.leave_bridge().await?;
                return Ok(Side::Native);
            }
            if self.shared.bridged(|bridged| bridged.issued(id)) {
                local = true;
            } else {
                let archive = session.archive(&self.shared.verified, None);
                match archive.holder(id).await? {
                    Holder::Gateway(_) => local = true,
                    Holder::Upstream(credential) => {
                        native.take_if(|native| *native != credential);
                        held.push(Resource::Response(id.clone()));
                    }
                    Holder::Nobody(error) => return Err(Error::State(error).into()),
                }
            }
        }
        if let Some(credential) = native.filter(|_| !local) {
            let identity = &self.shared.verified.caller.identity;
            let cache = &*session.runtime.cache;
            match verify(cache, identity, &held, &credential).await {
                Ok(()) => {
                    self.leave_bridge().await?;
                    return Ok(Side::Native);
                }
                Err(Error::Resource(resource::Error::NotFound)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        if self.state.is_running() {
            return Err(Refused::Busy);
        }
        if event.refers && self.holds_buffers() {
            return Err(Refused::Buffered);
        }
        if local || held.is_empty() && self.bridged.as_ref() == Some(&model) {
            self.bridged = Some(model);
            return Ok(Side::Bridge);
        }
        self.leave_bridge().await?;
        let mut connect = copy(&self.shared.connect.route, &self.shared.connect.handshake);
        connect.route.model = Some(model.clone());
        // The gateway can have a copy of a file for the other upstreams.
        let files = held.iter().any(|r| matches!(r, Resource::File(_)));
        connect.route.resources.extend(held);
        match session.open(connect, deadline).await {
            // The bridge would have left the current connection alone.
            Ok(_) if self.holds_buffers() => Err(Refused::Buffered),
            Ok(opened) => {
                let link = Link::new(opened, &session, &self.shared.verified);
                self.connected(link.ok_or(Error::NoTarget)?, model).await;
                Ok(Side::Opened)
            }
            Err(Error::NoTarget) => {
                self.bridged = Some(model);
                Ok(Side::Bridge)
            }
            Err(Error::Resource(resource::Error::NotFound)) if files => Ok(Side::Bridge),
            Err(Error::Resource(resource::Error::NotFound)) if event.previous.is_some() => {
                Err(Error::State(StateError::Missing).into())
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn connected(&mut self, link: Link, model: String) {
        let Link {
            incoming,
            mut upstream,
        } = link;
        upstream.product = Some(model);
        if let Some(mut old) = self.native.replace(upstream) {
            let _ = old.outgoing.send(Frame::Close(None)).now_or_never();
        }
        self.state.connected();
        self.bridged = None;
        let _ = self.signals.send(Signal::Link(incoming)).await;
    }
}
