//! A compiled channel and its clients. Preparing an exchange does no network I/O.
use crate::{
    Connection,
    channel::{Channel, ChannelReply, ChannelUpgrade, Failure, SocketChannel, Target},
    client::{self, OutboundClient},
    engine::{Capture, Upstream},
    protocol::Operation,
    transport::{Handshake, Request, Response},
};
use futures_util::future::BoxFuture;
use http::header::SEC_WEBSOCKET_PROTOCOL;
use std::sync::Arc;

pub type SendRequest = BoxFuture<'static, Result<Response, Failure>>;
pub type Upgrade = BoxFuture<'static, Result<Connection, Failure>>;

/// Channel implementations can differ between providers in one router.
pub trait Endpoint: Send + Sync {
    fn operations(&self, model: Option<&str>) -> &[Operation];
    /// Whether an operation takes a native request for this form of reply.
    fn serves(&self, model: Option<&str>, operation: Operation, _stream: bool) -> bool {
        self.operations(model).contains(&operation)
    }
    fn usage_supplement(&self) -> Option<Arc<dyn crate::metering::Supplement>> {
        None
    }
    fn tracks_exchanges(&self) -> bool {
        false
    }
    fn generation_requirements(
        &self,
        _model: Option<&str>,
        _operation: Operation,
    ) -> crate::convert::generation::Requirements {
        Default::default()
    }
    fn prepare(
        &self,
        target: &Target,
        request: Request,
        log: Option<Capture>,
    ) -> Result<SendRequest, Failure>;
    /// Renew the credential whose version `refused` the provider no longer
    /// accepts. Returns whether a newer version can be used.
    fn renew(&self, _: &Target, _refused: i64) -> BoxFuture<'static, bool> {
        Box::pin(async { false })
    }
    fn supports_socket(&self) -> bool {
        false
    }
    fn handshake(&self, _: &Target, _: Handshake, _: Option<Capture>) -> Result<Upgrade, Failure> {
        Err(Failure::InvalidResponse("websocket unavailable".into()))
    }
}

type Open<C> = fn(&Adapter<C>, &Target, Handshake, Option<Capture>) -> Result<Upgrade, Failure>;

struct Adapter<C> {
    channel: Arc<C>,
    client: Arc<dyn OutboundClient>,
    socket: Option<(Arc<dyn OutboundClient>, Open<C>)>,
}

pub fn http<C>(channel: Arc<C>, client: Arc<dyn OutboundClient>) -> Arc<dyn Endpoint>
where
    C: Channel + Send + Sync + 'static,
    C::Reply: Send + 'static,
{
    Arc::new(Adapter {
        channel,
        client,
        socket: None,
    })
}

pub fn dual<C>(
    channel: Arc<C>,
    client: Arc<dyn OutboundClient>,
    socket: Arc<dyn OutboundClient>,
) -> Arc<dyn Endpoint>
where
    C: SocketChannel + Send + Sync + 'static,
    C::Reply: Send + 'static,
    C::Upgrade: Send + 'static,
{
    Arc::new(Adapter {
        channel,
        client,
        socket: Some((socket, upgrade::<C>)),
    })
}

impl<C, S> Upstream<C, S>
where
    C: Channel + Send + Sync + 'static,
    C::Reply: Send + 'static,
{
    pub fn http_endpoint(&self) -> Arc<dyn Endpoint> {
        http(self.channel.clone(), self.http.clone())
    }
}

impl<C, S> Upstream<C, S>
where
    C: SocketChannel + Send + Sync + 'static,
    C::Reply: Send + 'static,
    C::Upgrade: Send + 'static,
{
    pub fn endpoint(&self) -> Arc<dyn Endpoint> {
        match &self.websocket {
            Some(socket) => dual(self.channel.clone(), self.http.clone(), socket.clone()),
            None => self.http_endpoint(),
        }
    }
}

impl<C> Endpoint for Adapter<C>
where
    C: Channel + Send + Sync + 'static,
    C::Reply: Send + 'static,
{
    fn operations(&self, model: Option<&str>) -> &[Operation] {
        self.channel.operations(model)
    }
    fn prepare(
        &self,
        target: &Target,
        request: Request,
        log: Option<Capture>,
    ) -> Result<SendRequest, Failure> {
        let (mut outbound, reply) = self.channel.prepare(target, request)?;
        let client = self.client.clone();
        Ok(Box::pin(async move {
            if let Some(c) = &log {
                c.request(&outbound.endpoint, &mut outbound.request);
            }
            let mut response = match client.send(&outbound.endpoint, outbound.request).await {
                Ok(r) => r,
                Err(e) => {
                    if let Some(c) = log {
                        c.fail(&e);
                    }
                    return Err(Failure::Transport(e.to_string()));
                }
            };
            if let Some(c) = log {
                c.response(&mut response);
            }
            reply.normalize(response)
        }))
    }
    fn supports_socket(&self) -> bool {
        self.socket.is_some()
    }
    fn handshake(
        &self,
        target: &Target,
        request: Handshake,
        log: Option<Capture>,
    ) -> Result<Upgrade, Failure> {
        let (_, open) = self
            .socket
            .as_ref()
            .ok_or_else(|| Failure::InvalidResponse("websocket unavailable".into()))?;
        open(self, target, request, log)
    }
}

fn upgrade<C>(
    adapter: &Adapter<C>,
    target: &Target,
    request: Handshake,
    log: Option<Capture>,
) -> Result<Upgrade, Failure>
where
    C: SocketChannel,
    C::Upgrade: Send + 'static,
{
    let (outbound, reply) = adapter.channel.prepare_connection(target, request)?;
    let client = adapter.socket.as_ref().unwrap().0.clone();
    let target = target.clone();
    Ok(Box::pin(async move {
        if let Some(c) = &log {
            c.request_head(&outbound.endpoint, &outbound.request);
        }
        match client.connect(&outbound.endpoint, outbound.request).await {
            Ok(client::Connection::Connected { handshake, socket }) => {
                let socket = if let Some(c) = log {
                    c.response_head(&handshake);
                    c.socket(socket)
                } else {
                    socket
                };
                Ok(Connection {
                    target: Some(target),
                    subprotocol: handshake
                        .headers
                        .get(SEC_WEBSOCKET_PROTOCOL)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned),
                    socket: reply.normalize(handshake.headers, socket)?,
                })
            }
            Ok(client::Connection::Rejected(mut response)) => {
                if let Some(c) = log {
                    c.response(&mut response);
                }
                Err(Failure::Rejected(response.status))
            }
            Err(e) => {
                if let Some(c) = log {
                    c.fail(&e);
                }
                Err(Failure::Transport(e.to_string()))
            }
        }
    }))
}
