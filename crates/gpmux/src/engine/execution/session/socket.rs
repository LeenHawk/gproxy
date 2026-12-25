//! The client side of a Responses connection. Every stream ID is a lane with
//! an upstream connection of its own, chosen when a request arrives. Targets
//! without a socket share one bridge, which keeps the turns that must not be
//! stored, and the audio that a stream buffers before it has an upstream.
//! Nothing here is spawned: the lanes only run while the client reads,
//! and dropping the connection cancels them.
mod event;
mod lane;

use super::{Session, Verified, bridge, copy, poll};
use crate::{
    Connect, Connection, Error,
    api::invalid,
    config::Manager,
    engine::duplex::{Client, payload, reconnect},
    transport::{Frame, Incoming, Socket, StreamError},
};
use event::{Bridged, Event, Kind, State};
use futures_util::{
    StreamExt,
    future::BoxFuture,
    sink,
    stream::{self, FuturesUnordered},
};
use lane::{Command, Link};
use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Semaphore, mpsc, watch},
    time::{Sleep, sleep, timeout},
};

/// None for events without a stream ID.
type Name = Option<String>;

/// Each lane can hold an upstream connection.
const LANES: usize = 32;
/// Events of one lane that wait for an earlier one.
const QUEUE: usize = 8;
const OUTPUT: usize = 16;
/// For the upstreams to receive a close frame.
const CLOSING: Duration = Duration::from_secs(1);

struct Shared {
    session: Session,
    manager: Option<Manager>,
    /// As the client asked for it. A model given here is the only one.
    connect: Connect,
    /// The upstream name of that model.
    native: Option<String>,
    verified: Verified,
    bridge: bridge::Entry,
    bridged: Mutex<Bridged>,
    /// Bytes of the events that wait in all lanes.
    waiting: Arc<Semaphore>,
    closing: watch::Sender<bool>,
}

impl Shared {
    /// The session with the current configuration.
    fn session(&self) -> Session {
        let mut session = self.session.clone();
        if let Some(manager) = &self.manager {
            session.runtime = manager.snapshot().runtime.clone();
        }
        session
    }

    fn bridged<T>(&self, read: impl FnOnce(&mut Bridged) -> T) -> T {
        read(&mut self.bridged.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Handle {
    commands: mpsc::Sender<Command>,
    state: Arc<State>,
    /// Order of the last use.
    used: u64,
}

impl Handle {
    fn is_idle(&self) -> bool {
        self.commands.capacity() == QUEUE && !self.state.is_busy()
    }

    /// Nothing is lost with its upstream connection.
    fn is_disposable(&self) -> bool {
        self.is_idle() && !self.state.has_buffers()
    }
}

/// `opened` serves the first lane.
pub(super) fn attach(
    session: Session,
    manager: Option<Manager>,
    connect: Connect,
    verified: Verified,
    opened: Option<Connection>,
) -> Connection {
    let config = &session.runtime.config;
    let limit = config.document_limit;
    let idle = opened
        .as_ref()
        .and_then(|c| c.target.as_ref())
        .map_or(config.stream_idle, |t| config.idle_for(&t.provider));
    let Connect { route, handshake } = copy(&connect.route, &connect.handshake);
    let route = crate::Route {
        operation: bridge::HTTP,
        ..route
    };
    let (entry, bridge) = bridge::open(session.clone(), manager.clone(), route, handshake);
    let (mut target, mut subprotocol, mut spare) = (None, None, None);
    if let Some(opened) = opened {
        (target, subprotocol) = (opened.target.clone(), opened.subprotocol.clone());
        spare = Link::new(opened, &session, &verified);
    }
    let shared = Shared {
        session,
        manager,
        connect,
        native: target.as_ref().and_then(|t| t.model.clone()),
        verified,
        bridge: entry,
        bridged: Mutex::default(),
        waiting: Arc::new(Semaphore::new(limit.min(u32::MAX as usize))),
        closing: watch::Sender::new(false),
    };
    let (send, input) = mpsc::channel(1);
    let (output, receive) = mpsc::channel(OUTPUT);
    let driver = Driver {
        shared: Arc::new(shared),
        input,
        output,
        receive,
        bridge: Some(bridge),
        spare,
        lanes: HashMap::new(),
        tasks: FuturesUnordered::new(),
        uses: 0,
        idle,
        sweep: Box::pin(sleep(idle)),
        open: true,
        ended: false,
    };
    let incoming = stream::unfold(driver, |mut driver| async move {
        let item = driver.next().await?;
        Some((item, driver))
    });
    let outgoing = sink::unfold(send, |send: mpsc::Sender<Frame>, frame: Frame| async move {
        let closing = matches!(frame, Frame::Close(_));
        let sent = send.send(frame).await;
        sent.map_err(|_| StreamError::Cancelled)?;
        if closing {
            // Hosts drop the connection right after this.
            let _ = timeout(CLOSING, send.closed()).await;
        }
        Ok(send)
    });
    Connection {
        target,
        subprotocol,
        socket: Socket {
            incoming: Box::pin(incoming),
            outgoing: Box::pin(outgoing),
        },
    }
}

async fn spare(link: &mut Option<Link>) -> Option<Result<Frame, StreamError>> {
    link.as_mut()?.incoming.next().await
}

struct Driver {
    shared: Arc<Shared>,
    input: mpsc::Receiver<Frame>,
    /// For new lanes.
    output: mpsc::Sender<Frame>,
    receive: mpsc::Receiver<Frame>,
    bridge: Option<Incoming<Frame>>,
    /// Opened by the handshake, and not used by a lane so far.
    spare: Option<Link>,
    /// Those that take new events. A removed one still finishes in `tasks`.
    lanes: HashMap<Name, Handle>,
    tasks: FuturesUnordered<BoxFuture<'static, ()>>,
    uses: u64,
    idle: Duration,
    sweep: Pin<Box<Sleep>>,
    /// The client can still send.
    open: bool,
    ended: bool,
}

impl Driver {
    async fn next(&mut self) -> Option<Result<Frame, StreamError>> {
        while !self.ended {
            tokio::select! {
                Some(frame) = self.receive.recv() => return Some(Ok(frame)),
                Some(()) = self.tasks.next(), if !self.tasks.is_empty() => {}
                item = poll(&mut self.bridge), if self.bridge.is_some() => match item {
                    Some(Ok(frame)) => {
                        self.shared.bridged(|bridged| bridged.observe(&frame));
                        return Some(Ok(frame));
                    }
                    _ => self.bridge = None,
                },
                item = spare(&mut self.spare), if self.spare.is_some() => match item {
                    Some(Ok(frame @ Frame::Data(_))) => return Some(Ok(frame)),
                    _ => self.spare = None,
                },
                frame = self.input.recv(), if self.open => match frame {
                    Some(frame @ Frame::Close(_)) => {
                        self.close().await;
                        return Some(Ok(frame));
                    }
                    Some(frame) => {
                        if let Some(answer) = self.accept(frame) {
                            self.ended |= matches!(answer, Frame::Close(_));
                            return Some(Ok(answer));
                        }
                    }
                    // Running responses can still end.
                    None => self.release(),
                },
                () = &mut self.sweep => self.sweep(),
            }
            if !self.open && self.tasks.is_empty() {
                break;
            }
        }
        self.ended = true;
        self.receive.try_recv().ok().map(Ok)
    }

    /// Take no more events. The lanes end once nothing is running.
    fn release(&mut self) {
        self.open = false;
        self.lanes.clear();
        (self.bridge, self.spare) = (None, None);
    }

    async fn close(&mut self) {
        self.shared.closing.send_replace(true);
        self.release();
        let lanes = async {
            loop {
                tokio::select! {
                    Some(_) = self.receive.recv() => {}
                    lane = self.tasks.next() => if lane.is_none() {
                        break;
                    }
                }
            }
        };
        let _ = timeout(CLOSING, lanes).await;
        self.tasks.clear();
        self.ended = true;
        self.input.close();
    }

    /// Give an event to its lane. Returns what the client gets at once.
    fn accept(&mut self, frame: Frame) -> Option<Frame> {
        if self.is_outdated() {
            return Some(reconnect());
        }
        let bytes = payload(&frame)?;
        let refuse = |name: Name, error: Error| Some(event::refusal(name.as_deref(), &error));
        let Ok(client) = serde_json::from_slice::<Client>(bytes) else {
            return refuse(None, invalid("event", "not a valid event"));
        };
        let (mut name, event) = Event::new(client, bytes);
        if name.as_deref().is_some_and(|name| !event::is_name(name)) {
            return refuse(name, invalid("stream_id", "not a valid stream ID"));
        }
        let mut frame = frame;
        if event.kind == Kind::Control {
            let Some(owner) = self.owner(&name, event.response.as_deref()) else {
                return Some(event::unknown_response(&frame, name.as_deref()));
            };
            if owner != name {
                frame = event::with_stream(frame, owner.as_deref()?);
                name = owner;
            }
        }
        let size = payload(&frame).map_or(0, <[u8]>::len);
        let waiting = &self.shared.waiting;
        // One event can be larger than all others together may be.
        let size = size.min(self.shared.session.runtime.config.document_limit) as u32;
        let Ok(budget) = waiting.clone().try_acquire_many_owned(size) else {
            return refuse(name, Error::Limit);
        };
        let command = Command {
            frame,
            event,
            _budget: budget,
        };
        let Some(lane) = self.lane(&name) else {
            return refuse(name, Error::Limit);
        };
        if lane.commands.try_send(command).is_err() {
            // The other lanes go on.
            return refuse(name, Error::Limit);
        }
        None
    }

    /// Without a manager a new configuration needs a new connection. Running
    /// responses may finish first.
    fn is_outdated(&self) -> bool {
        self.shared.manager.is_none()
            && self.shared.session.runtime.current().is_err()
            && self.lanes.values().all(Handle::is_idle)
            && self.shared.bridge.is_idle()
    }

    /// The lane that a control event is about. One that names a response only
    /// reaches the lane of this response.
    fn owner(&self, name: &Name, response: Option<&str>) -> Option<Name> {
        let Some(id) = response else {
            return Some(name.clone());
        };
        let native = |lane: &Name| {
            let lane = self.lanes.get(lane);
            lane.is_some_and(|lane| lane.state.issued(id))
        };
        let bridged = self.shared.bridged(|bridged| bridged.lanes(id));
        if native(name) || bridged.contains(name) {
            return Some(name.clone());
        }
        if name.is_some() {
            return None;
        }
        // Without a stream ID the response has to be unmistakable.
        let mut owners = self.lanes.keys().filter(|lane| native(lane));
        let mut owners = owners.by_ref().chain(&bridged);
        let owner = owners.next()?;
        owners.all(|other| other == owner).then(|| owner.clone())
    }

    /// None if every lane is at work.
    fn lane(&mut self, name: &Name) -> Option<&Handle> {
        if !self.lanes.contains_key(name) {
            // Released lanes may still be closing.
            if self.lanes.len() >= LANES && !self.evict() || self.tasks.len() >= 2 * LANES {
                return None;
            }
            let (commands, receive) = mpsc::channel(QUEUE);
            let state = Arc::new(State::default());
            self.tasks.push(Box::pin(lane::run(
                self.shared.clone(),
                name.clone(),
                state.clone(),
                receive,
                self.output.clone(),
                self.spare.take(),
            )));
            let handle = Handle {
                commands,
                state,
                used: 0,
            };
            self.lanes.insert(name.clone(), handle);
        }
        self.uses += 1;
        let lane = self.lanes.get_mut(name)?;
        lane.used = self.uses;
        Some(lane)
    }

    fn evict(&mut self) -> bool {
        let idle = self.lanes.iter().filter(|(_, lane)| lane.is_disposable());
        let oldest = idle.min_by_key(|(_, lane)| lane.used);
        let oldest = oldest.map(|(name, _)| name.clone());
        oldest.is_some_and(|name| self.lanes.remove(&name).is_some())
    }

    /// An open upstream connection counts as load of its credential. Only the
    /// lane used last keeps an idle one, and those with buffers at the upstream.
    fn sweep(&mut self) {
        let (last, idle) = (self.uses, self.idle);
        self.lanes.retain(|_, lane| {
            lane.used == last || !lane.is_disposable() || lane.state.idle_for() < idle
        });
        let pause = (idle / 2).max(Duration::from_secs(1));
        self.sweep.set(sleep(pause));
    }
}
