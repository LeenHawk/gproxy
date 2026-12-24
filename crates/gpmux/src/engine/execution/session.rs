use super::{Bounds, Runtime, bridge, now_ms};
use crate::{
    Call, Connect, Connection, Error, Gateway, Reply,
    billing::policy::Ceiling,
    convert::state::issued_at,
    oauth::{Grant, Issuer},
    store::{
        Store,
        identity::{Account, Caller},
    },
};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};

type GrantCeiling = dyn Fn(&Grant) -> Option<Ceiling> + Send + Sync;

/// An interactive account has already signed in at the host. Only the
/// selected organization is checked here. Bearer credentials stay private.
pub enum Entrance {
    Session(Account),
    Key(String),
    OAuth {
        issuer: Arc<Issuer<Store>>,
        token: String,
        resource: Option<String>,
        /// Apply the verified grant's scopes and client/actor policy.
        ceiling: Arc<GrantCeiling>,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Verified {
    pub caller: Caller,
    pub grant: Option<Ceiling>,
}

impl Entrance {
    pub(crate) async fn verify(&self, store: &Store) -> Result<Verified, Error> {
        let now = now_ms();
        let mut grant = None;
        let caller = match self {
            Self::Session(account) => store.authenticate_session(account).await,
            Self::Key(key) => store.authenticate_key(key, now).await,
            Self::OAuth {
                issuer,
                token,
                resource,
                ceiling,
            } => {
                let verified = issuer
                    .authenticate(token, resource.as_deref(), now)
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::Forbidden)?;
                grant = Some(ceiling(&verified).ok_or(Error::Forbidden)?);
                store.authenticate_grant(&verified, now).await
            }
        }
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Forbidden)?;
        Ok(Verified { caller, grant })
    }
}

#[derive(Clone)]
pub struct Session {
    pub(super) runtime: Arc<Runtime>,
    pub(super) entrance: Arc<Entrance>,
    pub(super) bounds: Arc<Bounds>,
}

impl Runtime {
    pub(crate) fn bind(self: &Arc<Self>, entrance: Arc<Entrance>, bounds: Arc<Bounds>) -> Session {
        Session {
            runtime: self.clone(),
            entrance,
            bounds,
        }
    }
    pub fn session(self: &Arc<Self>, entrance: Entrance) -> Session {
        Session {
            runtime: self.clone(),
            entrance: Arc::new(entrance),
            bounds: Default::default(),
        }
    }
}

impl Session {
    pub fn with_bounds(mut self, bounds: Bounds) -> Self {
        self.bounds = Arc::new(bounds);
        self
    }

    /// The start of every request. A replaced snapshot accepts none.
    pub(super) fn begin(&self) -> Result<Instant, Error> {
        self.runtime.current()?;
        Instant::now()
            .checked_add(self.runtime.config.deadline)
            .ok_or(Error::Limit)
    }
}

impl Gateway for Session {
    async fn execute(&self, call: Call) -> Result<Reply, Error> {
        let deadline = self.begin()?;
        self.http(call, deadline.into_std(), None).await
    }
    async fn connect(&self, connect: Connect) -> Result<Connection, Error> {
        self.connect_with(connect, None).await
    }
}
impl Session {
    pub(crate) async fn connect_with(
        &self,
        connect: Connect,
        manager: Option<crate::config::Manager>,
    ) -> Result<Connection, Error> {
        let deadline = self.begin()?;
        if connect.route.model.is_none() && connect.route.operation == bridge::SOCKET {
            timeout_at(deadline, self.entrance.verify(&self.runtime.store))
                .await
                .map_err(|_| Error::Limit)??;
            return Ok(self.deferred(connect, manager));
        }
        timeout_at(
            deadline,
            self.socket(connect, manager, true, deadline.into_std()),
        )
        .await
        .map_err(|_| Error::Limit)?
    }

    /// Prefer a target with a native socket. Without one, every response of a
    /// Responses connection is an HTTP call of its own.
    async fn socket(
        &self,
        connect: Connect,
        manager: Option<crate::config::Manager>,
        native: bool,
        deadline: std::time::Instant,
    ) -> Result<Connection, Error> {
        let Connect { route, handshake } = connect;
        if route.operation != bridge::SOCKET {
            return self.open(Connect { route, handshake }, deadline).await;
        }
        if native {
            let connect = Connect {
                route: route.clone(),
                handshake: crate::transport::Handshake {
                    method: handshake.method.clone(),
                    path: handshake.path.clone(),
                    query: handshake.query.clone(),
                    headers: handshake.headers.clone(),
                    body: (),
                },
            };
            match self.open(connect, deadline).await {
                Err(Error::NoTarget | Error::Forbidden) => {}
                opened => return opened,
            }
        }
        let route = crate::Route {
            operation: bridge::HTTP,
            ..route
        };
        self.check(&route, deadline).await?;
        Ok(bridge::open(self.clone(), manager, route, handshake))
    }
}

impl Session {
    /// Responses sends its routing metadata in response.create, after the
    /// downstream upgrade. Hand the two halves over without a forwarding task.
    fn deferred(&self, connect: Connect, manager: Option<crate::config::Manager>) -> Connection {
        use crate::transport::{Frame, Message, Socket, StreamError};
        use futures_util::{SinkExt, StreamExt, sink, stream};
        #[derive(serde::Deserialize)]
        struct First {
            #[serde(rename = "type")]
            kind: String,
            model: String,
            previous_response_id: Option<String>,
        }
        let (notify, incoming) = tokio::sync::oneshot::channel();
        let start = Some((self.clone(), connect, notify, manager));
        let outgoing = sink::unfold((start, None), |(start, active), frame: Frame| async move {
            let mut outgoing = match start {
                Some((mut session, mut connect, notify, manager)) => {
                    if let Some(manager) = &manager {
                        session.runtime = manager.snapshot().runtime.clone();
                    }
                    let bytes = match &frame {
                        Frame::Data(Message::Text(s)) => s.as_bytes(),
                        Frame::Data(Message::Binary(b)) => b.as_ref(),
                        Frame::Close(_) => return Err(StreamError::Cancelled),
                    };
                    let first = serde_json::from_slice::<First>(bytes).map_err(|_| {
                        StreamError::Client("expected response.create with model".into())
                    })?;
                    if first.kind != "response.create" || first.model.is_empty() {
                        return Err(StreamError::Client(
                            "expected response.create with model".into(),
                        ));
                    }
                    connect.route.model = Some(first.model);
                    let held = crate::engine::routing::references(bytes)
                        .map_err(|e| StreamError::Processing(Box::new(e)))?;
                    connect.route.resources.extend(held);
                    // No upstream can resolve an ID of the gateway.
                    let stored = first
                        .previous_response_id
                        .as_deref()
                        .is_some_and(|id| issued_at(id).is_some());
                    if let Some(id) = first.previous_response_id
                        && !stored
                    {
                        connect.route.resources.push(crate::Resource::Response(id));
                    }
                    let deadline = session
                        .begin()
                        .map_err(|e| StreamError::Processing(Box::new(e)))?;
                    let opened = session.socket(connect, manager, !stored, deadline.into_std());
                    let opened = timeout_at(deadline, opened)
                        .await
                        .map_err(|_| StreamError::Upstream("upgrade deadline exceeded".into()))?
                        .map_err(|e| StreamError::Processing(Box::new(e)))?;
                    notify
                        .send(opened.socket.incoming)
                        .map_err(|_| StreamError::Cancelled)?;
                    opened.socket.outgoing
                }
                None => active.ok_or(StreamError::Cancelled)?,
            };
            outgoing.send(frame).await?;
            Ok((None, Some(outgoing)))
        });
        let incoming =
            stream::once(async move { incoming.await.unwrap_or_else(|_| stream::empty().boxed()) })
                .flatten();
        Connection {
            target: None,
            subprotocol: None,
            socket: Socket {
                incoming: Box::pin(incoming),
                outgoing: Box::pin(outgoing),
            },
        }
    }
}
