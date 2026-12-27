//! The vendor libraries prepare absolute requests. The host owns the clients,
//! including the HTTP/1 client used for upgrades. Neither side buffers a stream.
use super::{Account, Provider};
use futures_util::{SinkExt, StreamExt, future};
use gproxy_protocol::{
    HttpBody, WireRequest, WireResponse,
    capability::{
        CapabilityError, CapabilityErrorKind, CapabilityErrorStage, CapabilityFuture,
        UpstreamConnection,
    },
    connection::{WebSocket, WsClose, WsFrame},
};
use gyrcora_client::{Connection, OutboundClient};
use gyrcora_protocol::transport::{
    Body, Close, Frame, Message, Request, Response, Socket, StreamError,
};
use std::sync::Arc;

pub(super) fn body(value: Body) -> HttpBody {
    match value {
        Body::Complete(b) => HttpBody::Bytes(b),
        Body::Stream(s) => HttpBody::Stream(Box::pin(s.map(|v| v.map_err(Into::into)))),
    }
}

fn incoming(value: HttpBody) -> Body {
    match value {
        HttpBody::Bytes(b) => Body::Complete(b),
        HttpBody::Stream(s) => {
            Body::Stream(Box::pin(s.map(|v| v.map_err(StreamError::Processing))))
        }
    }
}

pub(super) fn response(r: WireResponse) -> Response {
    Response {
        status: r.status,
        headers: r.headers,
        body: incoming(r.body),
    }
}

pub(super) fn request<B>(r: Request<B>) -> WireRequest<B> {
    WireRequest {
        method: r.method,
        path: r.path,
        query: r.query,
        headers: r.headers,
        body: r.body,
    }
}

fn split<B>(req: http::Request<B>) -> (String, Request<B>) {
    let (parts, body) = req.into_parts();
    let uri = parts.uri;
    let base = format!(
        "{}://{}",
        uri.scheme_str().unwrap_or("https"),
        uri.authority().map_or("", |a| a.as_str())
    );
    (
        base,
        Request {
            method: parts.method,
            headers: parts.headers,
            path: uri.path().into(),
            query: uri.query().map(str::to_owned),
            body,
        },
    )
}

fn failed(_: gyrcora_client::Error) -> CapabilityError {
    CapabilityError::new(
        CapabilityErrorKind::Transport,
        CapabilityErrorStage::Start,
        "upstream transport failed",
    )
}

pub(super) struct Client {
    pub http: Arc<dyn OutboundClient>,
    pub socket: Option<Arc<dyn OutboundClient>>,
    pub rotation: Option<(Arc<Provider>, Arc<Account>)>,
}

impl gproxy_client::OutboundClient for Client {
    fn send<'a>(
        &'a self,
        request: http::Request<HttpBody>,
    ) -> CapabilityFuture<'a, Result<WireResponse, CapabilityError>> {
        Box::pin(async move {
            let head = self.rotation.as_ref().map(|_| {
                let mut head = http::Request::new(());
                *head.method_mut() = request.method().clone();
                *head.uri_mut() = request.uri().clone();
                *head.headers_mut() = request.headers().clone();
                head
            });
            let (base, req) = split(request.map(incoming));
            let mut r = self.http.send(&base, req).await.map_err(failed)?;
            if let (Some((provider, account)), Some(head)) = (&self.rotation, head) {
                provider.rotate(account, &head, &mut r.headers).await?;
            }
            Ok(WireResponse {
                status: r.status,
                headers: r.headers,
                body: body(r.body),
            })
        })
    }

    fn connect<'a>(
        &'a self,
        request: http::Request<()>,
    ) -> CapabilityFuture<'a, Result<UpstreamConnection, CapabilityError>> {
        Box::pin(async move {
            let client = self.socket.as_ref().ok_or_else(|| {
                CapabilityError::new(
                    CapabilityErrorKind::Unsupported,
                    CapabilityErrorStage::Start,
                    "websocket disabled",
                )
            })?;
            let (base, req) = split(request);
            Ok(match client.connect(&base, req).await.map_err(failed)? {
                Connection::Rejected(r) => UpstreamConnection::Rejected(WireResponse {
                    status: r.status,
                    headers: r.headers,
                    body: body(r.body),
                }),
                Connection::Connected { handshake, socket } => UpstreamConnection::Connected {
                    handshake: WireResponse {
                        status: handshake.status,
                        headers: handshake.headers,
                        body: (),
                    },
                    socket: WebSocket {
                        incoming: Box::pin(
                            socket.incoming.map(|v| v.map(frame).map_err(Into::into)),
                        ),
                        outgoing: Box::pin(
                            socket.outgoing.sink_map_err(Into::into).with_flat_map(|v| {
                                futures_util::stream::iter(host_frame(v).map(Ok))
                            }),
                        ),
                    },
                },
            })
        })
    }
}

fn frame(value: Frame) -> WsFrame {
    match value {
        Frame::Data(Message::Text(v)) => WsFrame::Text(v),
        Frame::Data(Message::Binary(v)) => WsFrame::Binary(v),
        Frame::Close(reason) => {
            WsFrame::Close(reason.map(|Close { code, reason }| WsClose { code, reason }))
        }
    }
}

fn host_frame(value: WsFrame) -> Option<Frame> {
    Some(match value {
        WsFrame::Text(v) => Frame::Data(Message::Text(v)),
        WsFrame::Binary(v) => Frame::Data(Message::Binary(v)),
        WsFrame::Close(reason) => {
            Frame::Close(reason.map(|WsClose { code, reason }| Close { code, reason }))
        }
        WsFrame::Ping(_) | WsFrame::Pong(_) => return None,
    })
}

pub(super) fn connection(value: UpstreamConnection) -> Connection {
    match value {
        UpstreamConnection::Rejected(r) => Connection::Rejected(response(r)),
        UpstreamConnection::Connected { handshake, socket } => Connection::Connected {
            handshake: Response {
                status: handshake.status,
                headers: handshake.headers,
                body: (),
            },
            socket: Socket {
                incoming: Box::pin(socket.incoming.filter_map(|v| {
                    future::ready(
                        v.map(host_frame)
                            .map_err(StreamError::Processing)
                            .transpose(),
                    )
                })),
                outgoing: Box::pin(
                    socket
                        .outgoing
                        .sink_map_err(StreamError::Processing)
                        .with(|v| future::ready(Ok(frame(v)))),
                ),
            },
        },
    }
}
