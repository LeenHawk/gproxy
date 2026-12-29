use super::{Runtime, bridge, now_ms};
use crate::{
    Call, Connect, Connection, Error, Gateway, Reply, Route,
    billing::policy::Ceiling,
    oauth::{Grant, Issuer},
    store::{
        Store,
        identity::{Account, Caller},
    },
    transport::{Frame, Handshake, Incoming, StreamError},
};
use futures_util::StreamExt;
use std::{pin::Pin, sync::Arc};
use tokio::time::{Instant, timeout_at};

mod live;
mod mount;
mod socket;

pub use mount::Mount;

type GrantCeiling = dyn Fn(&Grant) -> Option<Ceiling> + Send + Sync;

/// An interactive account has already signed in at the host. Only the
/// selected organization is checked here. Bearer credentials stay private.
pub enum Entrance {
    Session(Account),
    Key(String),
    /// The host has already authenticated this caller.
    Verified(Caller),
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
            Self::Verified(caller) => Ok(Some(caller.clone())),
            Self::OAuth {
                issuer,
                token,
                resource,
                ceiling,
            } => {
                match issuer
                    .authenticate(token, resource.as_deref(), now)
                    .await
                    .map_err(|_| Error::Unavailable)?
                {
                    Some(verified) => {
                        grant = Some(ceiling(&verified).ok_or(Error::Forbidden)?);
                        store.authenticate_grant(&verified, now).await
                    }
                    // A migrated v4 key may have no prefix at all. An OAuth
                    // grant that fails its policy above never takes this path.
                    None => store.authenticate_key(token, now).await,
                }
            }
        }
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Unauthenticated)?;
        Ok(Verified { caller, grant })
    }
}

#[derive(Clone)]
pub struct Session {
    pub(super) runtime: Arc<Runtime>,
    pub(super) entrance: Arc<Entrance>,
    pub(super) client_ip: Option<std::net::IpAddr>,
    pub(super) mount: Option<Arc<Mount>>,
}

impl Runtime {
    pub(crate) fn bind(
        self: &Arc<Self>,
        entrance: Arc<Entrance>,
        client_ip: Option<std::net::IpAddr>,
        mount: Option<Arc<Mount>>,
    ) -> Session {
        Session {
            runtime: self.clone(),
            entrance,
            client_ip,
            mount,
        }
    }
    pub fn session(self: &Arc<Self>, entrance: Entrance) -> Session {
        Session {
            runtime: self.clone(),
            entrance: Arc::new(entrance),
            client_ip: None,
            mount: None,
        }
    }
}

impl Session {
    /// The start of every request. A replaced snapshot accepts none.
    pub(super) fn begin(&self) -> Result<Instant, Error> {
        self.runtime.current()?;
        Instant::now()
            .checked_add(self.runtime.config.deadline)
            .ok_or(Error::Limit)
    }
}

const LIVE: crate::protocol::Operation =
    <crate::protocol::operation::gemini::Live as crate::protocol::DuplexOperation>::OPERATION;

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
        let deferred = connect.route.model.is_none();
        let connect = async {
            match connect.route.operation {
                bridge::SOCKET => {}
                LIVE if deferred => {
                    self.entrance.verify(&self.runtime.store).await?;
                    return Ok(live::attach(self.clone(), manager, connect));
                }
                _ => return self.open(connect, deadline.into_std()).await,
            }
            let verified = self.entrance.verify(&self.runtime.store).await?;
            let opened = if deferred {
                None
            } else {
                let connect = copy(&connect.route, &connect.handshake);
                self.prefer_native(connect, deadline.into_std()).await?
            };
            let session = self.clone();
            Ok(socket::attach(session, manager, connect, verified, opened))
        };
        timeout_at(deadline, connect)
            .await
            .map_err(|_| Error::Limit)?
    }

    /// None if every response has to be an HTTP call of its own, which some
    /// target can serve.
    async fn prefer_native(
        &self,
        connect: Connect,
        deadline: std::time::Instant,
    ) -> Result<Option<Connection>, Error> {
        let route = crate::Route {
            operation: bridge::HTTP,
            ..connect.route.clone()
        };
        match self.open(connect, deadline).await {
            Err(Error::NoTarget) => {}
            opened => return opened.map(Some),
        }
        self.check(&route, deadline).await?;
        Ok(None)
    }
}

type Outgoing = Pin<Box<dyn futures_util::Sink<Frame, Error = StreamError> + Send>>;

fn copy(route: &Route, handshake: &Handshake) -> Connect {
    Connect {
        route: route.clone(),
        handshake: Handshake {
            method: handshake.method.clone(),
            path: handshake.path.clone(),
            query: handshake.query.clone(),
            headers: handshake.headers.clone(),
            body: (),
        },
    }
}

async fn poll(incoming: &mut Option<Incoming<Frame>>) -> Option<Result<Frame, StreamError>> {
    incoming.as_mut()?.next().await
}
