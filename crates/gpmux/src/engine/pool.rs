//! Long-lived channels and clients, resolved when configuration is applied.
use super::{
    Capture, Metering,
    upstream::{prepare_connection, prepare_with},
};
use crate::{
    api::Connection,
    channel::{Channel, ChannelUpgrade, Failure, SocketChannel, Target},
    client::{self, Client, ClientPool, ConnectionConfig, OutboundClient},
    rewrite::{Context, Facts},
    transport::{Handshake, Request, Response},
};
use arc_swap::ArcSwap;
use futures_util::lock::Mutex;
use http::header::SEC_WEBSOCKET_PROTOCOL;
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, PartialEq)]
pub struct UpstreamConfig<S> {
    /// Settings shared by every credential of the provider.
    pub channel: S,
    pub connection: ConnectionConfig,
    pub websocket: bool,
}

type Upstreams<C, S> = HashMap<String, Arc<Upstream<C, S>>>;

pub struct UpstreamPool<C, S> {
    clients: ClientPool,
    updating: Mutex<()>,
    upstreams: ArcSwap<Upstreams<C, S>>,
}

impl<C, S: PartialEq> UpstreamPool<C, S> {
    pub fn new(clients: ClientPool) -> Self {
        Self {
            clients,
            updating: Mutex::new(()),
            upstreams: ArcSwap::from_pointee(HashMap::new()),
        }
    }

    /// Replace the full provider set, keeping every unchanged channel and client.
    /// An error leaves the current set in place.
    pub async fn update(
        &self,
        configs: HashMap<String, UpstreamConfig<S>>,
        build: impl Fn(&S) -> C,
    ) -> Result<(), Arc<client::Error>> {
        let _updating = self.updating.lock().await;
        let current = self.upstreams.load_full();
        let mut next = HashMap::with_capacity(configs.len());
        for (provider, config) in configs {
            let upstream = match current.get(&provider) {
                Some(old) if old.config == config => old.clone(),
                old => Arc::new(Upstream::new(&self.clients, old, config, &build).await?),
            };
            next.insert(provider, upstream);
        }
        self.upstreams.store(Arc::new(next));
        Ok(())
    }

    /// The returned instance stays usable after an update replaces or removes it.
    pub fn get(&self, provider: &str) -> Option<Arc<Upstream<C, S>>> {
        self.upstreams.load().get(provider).cloned()
    }
}

pub struct Upstream<C, S> {
    config: UpstreamConfig<S>,
    pub(super) channel: Arc<C>,
    pub(super) http: Arc<Client>,
    pub(super) websocket: Option<Arc<Client>>,
}

impl<C, S: PartialEq> Upstream<C, S> {
    async fn new(
        clients: &ClientPool,
        old: Option<&Arc<Self>>,
        config: UpstreamConfig<S>,
        build: &impl Fn(&S) -> C,
    ) -> Result<Self, Arc<client::Error>> {
        let connected = old.filter(|old| old.config.connection == config.connection);
        let http = match connected {
            Some(old) => old.http.clone(),
            None => clients.get(&config.connection).await?,
        };
        let websocket = if config.websocket {
            Some(match connected.and_then(|old| old.websocket.clone()) {
                Some(client) => client,
                None => clients.get_websocket(&config.connection).await?,
            })
        } else {
            None
        };
        let channel = match old {
            Some(old) if old.config.channel == config.channel => old.channel.clone(),
            _ => Arc::new(build(&config.channel)),
        };
        Ok(Self {
            config,
            channel,
            http,
            websocket,
        })
    }
}

impl<C: Channel, S> Upstream<C, S> {
    pub async fn execute(
        &self,
        target: &Target,
        context: Context,
        facts: Facts<'_>,
        request: Request,
    ) -> Result<(Response, Context), Failure> {
        self.execute_with(target, context, facts, request, None)
            .await
    }

    /// Install an optional observer for this call. Unmetered operations skip it.
    pub async fn execute_with(
        &self,
        target: &Target,
        context: Context,
        facts: Facts<'_>,
        request: Request,
        metering: Option<Metering>,
    ) -> Result<(Response, Context), Failure> {
        self.execute_observed(target, context, facts, request, metering, None)
            .await
    }

    /// Capture the physical exchange outside channel shaping. Metering stays
    /// inside the channel boundary, on the standard protocol.
    pub async fn execute_observed(
        &self,
        target: &Target,
        context: Context,
        facts: Facts<'_>,
        request: Request,
        metering: Option<Metering>,
        capture: Option<Capture>,
    ) -> Result<(Response, Context), Failure> {
        let (mut outbound, reply) = prepare_with(
            self.channel.as_ref(),
            target,
            context,
            facts,
            request,
            metering,
        )?;
        if let Some(log) = &capture {
            log.upstream(target);
            log.rewrites(reply.rewrites());
            log.request(&outbound.endpoint, &mut outbound.request);
        }
        let mut response = match self.http.send(&outbound.endpoint, outbound.request).await {
            Ok(response) => response,
            Err(e) => {
                if let Some(log) = capture {
                    log.fail(&e);
                }
                return Err(transport(e));
            }
        };
        if let Some(log) = capture {
            log.response(&mut response);
        }
        reply.normalize(response)
    }
}

impl<C: SocketChannel, S> Upstream<C, S> {
    /// Observe each standard turn after the channel has normalized the socket.
    pub async fn connect_metered(
        &self,
        target: &Target,
        context: Context,
        facts: Facts<'_>,
        handshake: Handshake,
        publish: impl FnMut(crate::metering::SocketUsage) + Send + 'static,
    ) -> Result<Connection, Failure> {
        let mut connection = self.connect(target, context, facts, handshake).await?;
        connection.socket = super::meter_socket(target.operation, connection.socket, publish);
        Ok(connection)
    }

    /// The context covers the handshake only. Each turn begins its own.
    pub async fn connect(
        &self,
        target: &Target,
        context: Context,
        facts: Facts<'_>,
        handshake: Handshake,
    ) -> Result<Connection, Failure> {
        self.connect_observed(target, context, facts, handshake, None)
            .await
    }

    /// Observe the physical upgrade and socket before channel normalization.
    pub async fn connect_observed(
        &self,
        target: &Target,
        context: Context,
        facts: Facts<'_>,
        handshake: Handshake,
        capture: Option<Capture>,
    ) -> Result<Connection, Failure> {
        let client = self
            .websocket
            .as_ref()
            .ok_or_else(|| Failure::Transport("WebSocket is disabled for this provider".into()))?;
        let (outbound, upgrade) =
            prepare_connection(self.channel.as_ref(), target, context, facts, handshake)?;
        if let Some(log) = &capture {
            log.upstream(target);
            log.request_head(&outbound.endpoint, &outbound.request);
        }
        match client.connect(&outbound.endpoint, outbound.request).await {
            Ok(client::Connection::Connected { handshake, socket }) => {
                let socket = match capture {
                    Some(log) => {
                        log.response_head(&handshake);
                        log.socket(socket)
                    }
                    None => socket,
                };
                let subprotocol = handshake
                    .headers
                    .get(SEC_WEBSOCKET_PROTOCOL)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                Ok(Connection {
                    target: Some(target.clone()),
                    subprotocol,
                    socket: upgrade.normalize(handshake.headers, socket)?,
                })
            }
            Ok(client::Connection::Rejected(mut response)) => {
                if let Some(log) = capture {
                    log.response(&mut response);
                }
                Err(Failure::Rejected(response.status))
            }
            Err(e) => {
                if let Some(log) = capture {
                    log.fail(&e);
                }
                Err(transport(e))
            }
        }
    }
}

fn transport(error: client::Error) -> Failure {
    // Backend error sources can include the upstream URL and query credentials.
    Failure::Transport(error.to_string())
}
