//! The transport contract: an already prepared absolute request goes out, a
//! complete response or an upgraded socket comes back. Implementations never
//! choose credentials, convert protocols or retry a consumed body.

use gproxy_protocol::{
    HttpBody, WireResponse,
    capability::{
        CapabilityError, CapabilityErrorKind, CapabilityErrorStage, CapabilityFuture,
        UpstreamConnection,
    },
};

/// Native clients must be shareable; WASM transports may own local JS handles.
#[cfg(not(target_arch = "wasm32"))]
pub trait ClientBounds: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> ClientBounds for T {}

#[cfg(target_arch = "wasm32")]
pub trait ClientBounds {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> ClientBounds for T {}

/// A host-selected HTTP client with optional WebSocket support.
///
/// Non-2xx responses remain complete responses. Implementations preserve
/// streaming bodies and enforce host-configured deadlines and transfer limits.
/// They must not implicitly retry a consumed body or forward authentication to a
/// different origin on redirect. Body-transfer errors stay on the returned body
/// stream; only failures before any response head arrives are returned here.
pub trait OutboundClient: ClientBounds {
    fn send<'a>(
        &'a self,
        request: http::Request<HttpBody>,
    ) -> CapabilityFuture<'a, Result<WireResponse<HttpBody>, CapabilityError>>;

    /// Optional duplex transport. A rejected handshake is `Ok(Rejected)` with
    /// its full HTTP response; transport failures are errors.
    fn connect<'a>(
        &'a self,
        _request: http::Request<()>,
    ) -> CapabilityFuture<'a, Result<UpstreamConnection, CapabilityError>> {
        Box::pin(async {
            Err(CapabilityError::new(
                CapabilityErrorKind::Unsupported,
                CapabilityErrorStage::Start,
                "this client does not support WebSocket connections",
            ))
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::Client;
    #[cfg(feature = "wreq")]
    use futures_util::{SinkExt, StreamExt};
    #[cfg(feature = "wreq")]
    use gproxy_protocol::connection::{TransportError, WebSocket, WsClose, WsFrame};
    #[cfg(feature = "wreq")]
    use http::{HeaderMap, HeaderValue, StatusCode, header};

    #[cfg(feature = "wreq")]
    fn start_error(source: impl std::error::Error + Send + Sync + 'static) -> CapabilityError {
        CapabilityError::with_source(
            CapabilityErrorKind::Transport,
            CapabilityErrorStage::Start,
            "upstream request failed before a response arrived",
            source,
        )
    }
    #[cfg(feature = "wreq")]
    fn boxed(source: impl std::error::Error + Send + Sync + 'static) -> TransportError {
        Box::new(source)
    }

    /// The upgrade layers own the handshake headers; a caller-supplied copy would
    /// be duplicated or contradict the generated key.
    #[cfg(feature = "wreq")]
    fn split_handshake_headers(headers: &mut HeaderMap) -> Vec<String> {
        let protocols = headers
            .get_all(header::SEC_WEBSOCKET_PROTOCOL)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        for name in [
            header::UPGRADE,
            header::CONNECTION,
            header::SEC_WEBSOCKET_KEY,
            header::SEC_WEBSOCKET_VERSION,
            header::SEC_WEBSOCKET_EXTENSIONS,
            header::SEC_WEBSOCKET_PROTOCOL,
        ] {
            headers.remove(name);
        }
        protocols
    }

    #[cfg(feature = "wreq")]
    fn handshake(status: StatusCode, headers: &HeaderMap<HeaderValue>) -> WireResponse<()> {
        WireResponse {
            status,
            headers: headers.clone(),
            body: (),
        }
    }

    impl OutboundClient for Client {
        fn send<'a>(
            &'a self,
            request: http::Request<HttpBody>,
        ) -> CapabilityFuture<'a, Result<WireResponse<HttpBody>, CapabilityError>> {
            match self {
                Client::Host(client) => client.send(request),
                #[cfg(feature = "wreq")]
                Client::Wreq(client) => {
                    let (parts, body) = request.into_parts();
                    Box::pin(wreq_send(client, parts, body))
                }
            }
        }

        fn connect<'a>(
            &'a self,
            request: http::Request<()>,
        ) -> CapabilityFuture<'a, Result<UpstreamConnection, CapabilityError>> {
            match self {
                Client::Host(client) => client.connect(request),
                #[cfg(feature = "wreq")]
                Client::Wreq(client) => Box::pin(wreq_connect(client, request.into_parts().0)),
            }
        }
    }

    #[cfg(feature = "wreq")]
    async fn wreq_send(
        client: &wreq::Client,
        parts: http::request::Parts,
        body: HttpBody,
    ) -> Result<WireResponse<HttpBody>, CapabilityError> {
        let body = match body {
            HttpBody::Bytes(bytes) => wreq::Body::from(bytes),
            HttpBody::Stream(stream) => wreq::Body::wrap_stream(stream),
        };
        let response = client
            .request(parts.method, parts.uri.to_string())
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(start_error)?;
        Ok(wire_response(response))
    }

    #[cfg(feature = "wreq")]
    fn wire_response(response: wreq::Response) -> WireResponse<HttpBody> {
        WireResponse {
            status: response.status(),
            headers: response.headers().clone(),
            body: HttpBody::Stream(Box::pin(
                response.bytes_stream().map(|chunk| chunk.map_err(boxed)),
            )),
        }
    }

    #[cfg(feature = "wreq")]
    async fn wreq_connect(
        client: &wreq::Client,
        mut parts: http::request::Parts,
    ) -> Result<UpstreamConnection, CapabilityError> {
        use wreq::ws::message::{CloseCode, CloseFrame, Message};
        let protocols = split_handshake_headers(&mut parts.headers);
        let mut response = client
            .websocket(parts.uri.to_string())
            .headers(parts.headers)
            .protocols(protocols)
            .send()
            .await
            .map_err(start_error)?;
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            // WebSocketResponse exposes the HTTP response via DerefMut.
            // Move it out to preserve the refusal body as an upstream stream.
            let inner = std::mem::replace(
                &mut *response,
                http::Response::new(wreq::Body::from(Vec::new())).into(),
            );
            return Ok(UpstreamConnection::Rejected(wire_response(inner)));
        }
        let head = handshake(response.status(), response.headers());
        let socket = response.into_websocket().await.map_err(start_error)?;
        let (sink, stream) = socket.split();
        let incoming = stream.map(|message| {
            message.map_err(boxed).map(|message| match message {
                Message::Text(text) => WsFrame::Text(text.as_str().to_owned()),
                Message::Binary(bytes) => WsFrame::Binary(bytes),
                Message::Ping(bytes) => WsFrame::Ping(bytes),
                Message::Pong(bytes) => WsFrame::Pong(bytes),
                Message::Close(Some(frame)) => WsFrame::Close(Some(WsClose {
                    code: u16::from(frame.code),
                    reason: frame.reason.as_str().to_owned(),
                })),
                Message::Close(None) => WsFrame::Close(None),
            })
        });
        let outgoing = sink.with(|frame: WsFrame| async move {
            Ok::<_, TransportError>(match frame {
                WsFrame::Text(text) => Message::Text(text.into()),
                WsFrame::Binary(bytes) => Message::Binary(bytes),
                WsFrame::Ping(bytes) => Message::Ping(bytes),
                WsFrame::Pong(bytes) => Message::Pong(bytes),
                WsFrame::Close(Some(close)) => Message::Close(Some(CloseFrame {
                    code: CloseCode::from(close.code),
                    reason: close.reason.into(),
                })),
                WsFrame::Close(None) => Message::Close(None),
            })
        });
        Ok(UpstreamConnection::Connected {
            handshake: head,
            socket: WebSocket {
                incoming: Box::pin(incoming),
                outgoing: Box::pin(outgoing),
            },
        })
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    use crate::Client;

    impl OutboundClient for Client {
        fn send<'a>(
            &'a self,
            request: http::Request<HttpBody>,
        ) -> CapabilityFuture<'a, Result<WireResponse<HttpBody>, CapabilityError>> {
            match self {
                #[cfg(feature = "fetch")]
                Client::Fetch(client) => client.send(request),
                Client::Host(client) => client.send(request),
            }
        }

        fn connect<'a>(
            &'a self,
            request: http::Request<()>,
        ) -> CapabilityFuture<'a, Result<UpstreamConnection, CapabilityError>> {
            match self {
                #[cfg(feature = "fetch")]
                Client::Fetch(client) => client.connect(request),
                Client::Host(client) => client.connect(request),
            }
        }
    }
}
