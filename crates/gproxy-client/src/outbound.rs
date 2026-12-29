use std::{future::Future, pin::Pin};

use gproxy_protocol::transport::{Handshake, Request, Response, Socket};

use crate::{Client, Error};

pub type ClientFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// The result of a WebSocket handshake.
pub enum Connection {
    /// The handshake response carries the selected subprotocol in its headers.
    Connected {
        handshake: Response<()>,
        socket: Socket,
    },
    Rejected(Response),
}

/// Sends prepared requests. `endpoint` is the scheme, authority and optional
/// base path; the request's path and query are appended without re-encoding.
///
/// Non-2xx responses are returned as responses. Implementations keep bodies
/// streaming, never replay a consumed body and never forward authentication to
/// another origin on redirect.
pub trait OutboundClient: Send + Sync {
    fn send<'a>(&'a self, endpoint: &'a str, request: Request) -> ClientFuture<'a, Response>;

    fn connect<'a>(
        &'a self,
        _endpoint: &'a str,
        _handshake: Handshake,
    ) -> ClientFuture<'a, Connection> {
        Box::pin(async { Err(Error::Unsupported("WebSocket connections")) })
    }
}

impl OutboundClient for Client {
    fn send<'a>(&'a self, endpoint: &'a str, request: Request) -> ClientFuture<'a, Response> {
        match self {
            #[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
            Self::Wreq(client) => Box::pin(native::wreq_send(client, endpoint, request)),
            #[cfg(all(feature = "fetch", target_arch = "wasm32"))]
            Self::Fetch(client) => client.send(endpoint, request),
            Self::Host(client) => client.send(endpoint, request),
        }
    }

    fn connect<'a>(
        &'a self,
        endpoint: &'a str,
        handshake: Handshake,
    ) -> ClientFuture<'a, Connection> {
        match self {
            #[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
            Self::Wreq(client) => Box::pin(native::wreq_connect(client, endpoint, handshake)),
            #[cfg(all(feature = "fetch", target_arch = "wasm32"))]
            Self::Fetch(client) => client.connect(endpoint, handshake),
            Self::Host(client) => client.connect(endpoint, handshake),
        }
    }
}

#[cfg(any(
    all(feature = "wreq", not(target_arch = "wasm32")),
    all(feature = "fetch", target_arch = "wasm32")
))]
pub(crate) fn url<B>(endpoint: &str, request: &Request<B>) -> String {
    let mut url = format!("{}{}", endpoint.trim_end_matches('/'), request.path);
    if let Some(query) = &request.query {
        url.push('?');
        url.push_str(query);
    }
    url
}

/// Remove the headers the upgrade layer generates and return the offered
/// subprotocols, which it takes separately.
#[cfg(any(
    all(feature = "wreq", not(target_arch = "wasm32")),
    all(feature = "workers", target_arch = "wasm32")
))]
pub(crate) fn split_handshake_headers(headers: &mut http::HeaderMap) -> Vec<String> {
    use http::header;
    let protocols = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|protocol| protocol.trim().to_owned())
        .filter(|protocol| !protocol.is_empty())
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

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
mod native {
    use std::future::ready;

    use futures_util::{SinkExt, StreamExt};
    use gproxy_protocol::transport::{
        Body, Close, Frame, Handshake, Message as Data, Request, Response, Socket, StreamError,
    };
    use http::StatusCode;

    use super::{Connection, split_handshake_headers, url};
    use crate::Error;

    fn start_error(source: impl std::error::Error + Send + Sync + 'static) -> Error {
        Error::Transport(Box::new(source))
    }

    /// Backend errors name the cause only in their source chain, which
    /// `StreamError::Upstream` cannot carry.
    fn stream_error(error: impl std::error::Error) -> StreamError {
        let mut message = error.to_string();
        let mut source = error.source();
        while let Some(cause) = source {
            message.push_str(": ");
            message.push_str(&cause.to_string());
            source = cause.source();
        }
        StreamError::Upstream(message)
    }

    fn wire(mut response: wreq::Response) -> Response {
        Response {
            status: response.status(),
            headers: std::mem::take(response.headers_mut()),
            body: Body::Stream(Box::pin(
                response
                    .bytes_stream()
                    .map(|chunk| chunk.map_err(stream_error)),
            )),
        }
    }

    pub(super) async fn wreq_send(
        client: &wreq::Client,
        endpoint: &str,
        request: Request,
    ) -> Result<Response, Error> {
        let url = url(endpoint, &request);
        let body = match request.body {
            Body::Complete(bytes) => wreq::Body::from(bytes),
            Body::Stream(stream) => wreq::Body::wrap_stream(stream),
        };
        client
            .request(request.method, url)
            .headers(request.headers)
            .body(body)
            .send()
            .await
            .map(wire)
            .map_err(start_error)
    }

    pub(super) async fn wreq_connect(
        client: &wreq::Client,
        endpoint: &str,
        mut request: Handshake,
    ) -> Result<Connection, Error> {
        use wreq::ws::message::{CloseCode, CloseFrame, Message};
        let url = url(endpoint, &request);
        let protocols = split_handshake_headers(&mut request.headers);
        let mut response = client
            .websocket(url)
            .headers(request.headers)
            .protocols(protocols)
            .send()
            .await
            .map_err(start_error)?;
        let status = response.status();
        if status != StatusCode::SWITCHING_PROTOCOLS {
            // The HTTP response is only reachable by reference, so move it out.
            let refusal = std::mem::replace(
                &mut *response,
                http::Response::new(wreq::Body::from(Vec::new())).into(),
            );
            return Ok(Connection::Rejected(wire(refusal)));
        }
        let headers = response.headers().clone();
        let (sink, stream) = response
            .into_websocket()
            .await
            .map_err(start_error)?
            .split();
        let incoming = stream.filter_map(|message| {
            ready(match message {
                Ok(Message::Text(text)) => {
                    Some(Ok(Frame::Data(Data::Text(text.as_str().to_owned()))))
                }
                Ok(Message::Binary(bytes)) => Some(Ok(Frame::Data(Data::Binary(bytes)))),
                Ok(Message::Ping(_) | Message::Pong(_)) => None,
                Ok(Message::Close(close)) => Some(Ok(Frame::Close(close.map(|close| Close {
                    code: close.code.into(),
                    reason: close.reason.as_str().to_owned(),
                })))),
                Err(error) => Some(Err(stream_error(error))),
            })
        });
        let outgoing = sink.sink_map_err(stream_error).with(|frame: Frame| {
            ready(Ok::<_, StreamError>(match frame {
                Frame::Data(Data::Text(text)) => Message::Text(text.into()),
                Frame::Data(Data::Binary(bytes)) => Message::Binary(bytes),
                Frame::Close(close) => Message::Close(close.map(|close| CloseFrame {
                    code: CloseCode::from(close.code),
                    reason: close.reason.into(),
                })),
            }))
        });
        Ok(Connection::Connected {
            handshake: Response {
                status,
                headers,
                body: (),
            },
            socket: Socket {
                incoming: Box::pin(incoming),
                outgoing: Box::pin(outgoing),
            },
        })
    }
}
