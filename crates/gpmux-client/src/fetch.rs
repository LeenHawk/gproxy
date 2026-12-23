//! The JS host's global `fetch`. Bodies stream in both directions. JS handles
//! are bound to the single wasm thread, so `SendWrapper` satisfies the
//! protocol's `Send` bounds.

use bytes::Bytes;
use futures_util::StreamExt;
use gpmux_protocol::transport::{Body, Handshake, Request, Response, StreamError};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use js_sys::{Function, Promise, Reflect, Uint8Array};
use send_wrapper::SendWrapper;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::{ClientFuture, Connection, Error, OutboundClient, outbound};

#[derive(Clone)]
pub struct FetchClient {
    fetch: SendWrapper<Function>,
    default_headers: HeaderMap,
    follow_redirects: bool,
}

impl std::fmt::Debug for FetchClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FetchClient")
    }
}

fn js_message(value: &JsValue) -> String {
    value
        .as_string()
        .or_else(|| {
            Reflect::get(value, &"message".into())
                .ok()
                .and_then(|message| message.as_string())
        })
        .unwrap_or_else(|| format!("{value:?}"))
}

fn start_error(value: JsValue) -> Error {
    Error::Transport(js_message(&value).into())
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Host(message.into())
}

fn stream_error(value: JsValue) -> StreamError {
    StreamError::Upstream(js_message(&value))
}

impl FetchClient {
    pub fn new() -> Result<Self, Error> {
        let fetch = Reflect::get(&js_sys::global(), &"fetch".into())
            .ok()
            .and_then(|fetch| fetch.dyn_into::<Function>().ok())
            .ok_or_else(|| invalid("no global fetch function"))?;
        Ok(Self {
            fetch: SendWrapper::new(fetch),
            default_headers: HeaderMap::new(),
            follow_redirects: false,
        })
    }

    pub(crate) fn with_config(config: &crate::ConnectionConfig) -> Result<Self, Error> {
        let mut client = Self::new()?;
        client.default_headers = config.default_headers()?;
        client.follow_redirects = config.redirect_max_hops > 0;
        Ok(client)
    }

    async fn call(&self, request: web_sys::Request) -> Result<web_sys::Response, Error> {
        let promise = self
            .fetch
            .call1(&JsValue::UNDEFINED, &request)
            .map_err(start_error)?
            .dyn_into::<Promise>()
            .map_err(|_| invalid("fetch did not return a promise"))?;
        JsFuture::from(promise)
            .await
            .map_err(start_error)?
            .dyn_into::<web_sys::Response>()
            .map_err(|_| invalid("fetch did not resolve to a Response"))
    }

    fn request(
        &self,
        url: &str,
        method: &http::Method,
        request_headers: &HeaderMap,
        body: Option<Body>,
    ) -> Result<web_sys::Request, Error> {
        let init = web_sys::RequestInit::new();
        init.set_method(method.as_str());
        init.set_redirect(if self.follow_redirects {
            web_sys::RequestRedirect::Follow
        } else {
            web_sys::RequestRedirect::Manual
        });
        let headers = web_sys::Headers::new().map_err(start_error)?;
        let defaults = self
            .default_headers
            .iter()
            .filter(|(name, _)| !request_headers.contains_key(*name));
        for (name, value) in defaults.chain(request_headers) {
            let value = value
                .to_str()
                .map_err(|_| invalid(format!("header `{name}` is not text")))?;
            headers.append(name.as_str(), value).map_err(start_error)?;
        }
        init.set_headers_headers(&headers);
        match body {
            None => {}
            Some(Body::Complete(bytes)) => {
                // Fetch rejects any body on GET and HEAD, even an empty one.
                if !bytes.is_empty() {
                    init.set_body_opt_u8_array(Some(&Uint8Array::from(&bytes[..])));
                }
            }
            Some(Body::Stream(stream)) => {
                let stream = stream.map(|chunk| {
                    chunk
                        .map(|bytes| JsValue::from(Uint8Array::from(&bytes[..])))
                        .map_err(|error| JsValue::from_str(&error.to_string()))
                });
                let readable = wasm_streams::ReadableStream::from_stream(stream);
                init.set_body_opt_readable_stream(Some(&readable.into_raw()));
                // Streaming request bodies require half duplex in the Fetch spec.
                let _ = Reflect::set(init.as_ref(), &"duplex".into(), &"half".into());
            }
        }
        web_sys::Request::new_with_str_and_init(url, &init).map_err(start_error)
    }

    fn head(response: &web_sys::Response) -> Result<(StatusCode, HeaderMap), Error> {
        let status = StatusCode::from_u16(response.status())
            .map_err(|_| invalid("fetch returned an invalid status"))?;
        let mut headers = HeaderMap::new();
        let entries = js_sys::try_iter(response.headers().as_ref())
            .map_err(start_error)?
            .ok_or_else(|| invalid("response headers are not iterable"))?;
        for entry in entries {
            let entry = entry.map_err(start_error)?;
            let pair = js_sys::Array::from(&entry);
            let (Some(name), Some(value)) = (pair.get(0).as_string(), pair.get(1).as_string())
            else {
                continue;
            };
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&value),
            ) {
                headers.append(name, value);
            }
        }
        Ok((status, headers))
    }

    fn response(response: &web_sys::Response) -> Result<Response, Error> {
        let (status, headers) = Self::head(response)?;
        let body = match response.body() {
            Some(raw) => Body::Stream(Box::pin(SendWrapper::new(
                wasm_streams::ReadableStream::from_raw(raw)
                    .into_stream()
                    .map(|chunk| {
                        chunk
                            .map(|value| Bytes::from(Uint8Array::new(&value).to_vec()))
                            .map_err(stream_error)
                    }),
            ))),
            None => Body::Complete(Bytes::new()),
        };
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

impl OutboundClient for FetchClient {
    fn send<'a>(&'a self, endpoint: &'a str, request: Request) -> ClientFuture<'a, Response> {
        Box::pin(SendWrapper::new(async move {
            let url = outbound::url(endpoint, &request);
            let request =
                self.request(&url, &request.method, &request.headers, Some(request.body))?;
            Self::response(&self.call(request).await?)
        }))
    }

    #[cfg(feature = "workers")]
    fn connect<'a>(
        &'a self,
        endpoint: &'a str,
        mut handshake: Handshake,
    ) -> ClientFuture<'a, Connection> {
        Box::pin(SendWrapper::new(async move {
            // Workers upgrade over http(s) URLs and reject ws(s) ones.
            let url = outbound::url(endpoint, &handshake)
                .replacen("wss://", "https://", 1)
                .replacen("ws://", "http://", 1);
            let headers = &mut handshake.headers;
            let protocols = outbound::split_handshake_headers(headers);
            headers.insert(http::header::UPGRADE, HeaderValue::from_static("websocket"));
            if !protocols.is_empty()
                && let Ok(value) = HeaderValue::from_str(&protocols.join(", "))
            {
                headers.insert(http::header::SEC_WEBSOCKET_PROTOCOL, value);
            }
            let request = self.request(&url, &handshake.method, &handshake.headers, None)?;
            let response = self.call(request).await?;
            if response.status() != StatusCode::SWITCHING_PROTOCOLS.as_u16() {
                return Self::response(&response).map(Connection::Rejected);
            }
            let (status, headers) = Self::head(&response)?;
            let socket = Reflect::get(&response, &"webSocket".into())
                .ok()
                .and_then(|socket| socket.dyn_into::<web_sys::WebSocket>().ok())
                .ok_or_else(|| invalid("101 response carries no webSocket"))?;
            Ok(Connection::Connected {
                handshake: Response {
                    status,
                    headers,
                    body: (),
                },
                socket: workers::accept(socket)?,
            })
        }))
    }

    #[cfg(not(feature = "workers"))]
    fn connect<'a>(
        &'a self,
        _endpoint: &'a str,
        _handshake: Handshake,
    ) -> ClientFuture<'a, Connection> {
        Box::pin(async {
            Err(Error::Unsupported(
                "WebSocket over fetch; enable `workers` or inject a host client",
            ))
        })
    }
}

#[cfg(feature = "workers")]
pub(crate) mod workers {
    use std::future::ready;

    use futures_channel::mpsc;
    use gpmux_protocol::transport::{Close, Frame, Message, Socket};
    use wasm_bindgen::closure::Closure;

    use super::*;

    /// Event listeners stay registered while the receiving stream lives.
    struct Listeners {
        socket: web_sys::WebSocket,
        _message: Closure<dyn FnMut(web_sys::MessageEvent)>,
        _close: Closure<dyn FnMut(web_sys::CloseEvent)>,
        _error: Closure<dyn FnMut(web_sys::Event)>,
    }

    impl Drop for Listeners {
        fn drop(&mut self) {
            self.socket.set_onmessage(None);
            self.socket.set_onclose(None);
            self.socket.set_onerror(None);
        }
    }

    fn failure(message: &str) -> StreamError {
        StreamError::Upstream(message.into())
    }

    /// `accept()` a Workers socket and expose it as a protocol socket.
    pub fn accept(socket: web_sys::WebSocket) -> Result<Socket, Error> {
        let accept = Reflect::get(&socket, &"accept".into())
            .ok()
            .and_then(|accept| accept.dyn_into::<Function>().ok())
            .ok_or_else(|| invalid("webSocket has no accept()"))?;
        accept.call0(&socket).map_err(start_error)?;
        socket.set_binary_type(web_sys::BinaryType::Arraybuffer);

        let (tx, rx) = mpsc::unbounded::<Result<Frame, StreamError>>();
        let message = {
            let tx = tx.clone();
            Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
                let data = event.data();
                let frame = if let Some(text) = data.as_string() {
                    Ok(Frame::Data(Message::Text(text.into())))
                } else if let Ok(buffer) = data.dyn_into::<js_sys::ArrayBuffer>() {
                    let bytes = Uint8Array::new(&buffer).to_vec();
                    Ok(Frame::Data(Message::Binary(bytes.into())))
                } else {
                    Err(failure("unsupported WebSocket message payload"))
                };
                let _ = tx.unbounded_send(frame);
            })
        };
        let close = {
            let tx = tx.clone();
            Closure::<dyn FnMut(web_sys::CloseEvent)>::new(move |event: web_sys::CloseEvent| {
                let frame = match event.code() {
                    // These are local observations, not legal wire close codes.
                    1005 => Ok(Frame::Close(None)),
                    1006 => Err(failure(
                        "WebSocket disconnected without a closing handshake",
                    )),
                    code => Ok(Frame::Close(Some(Close {
                        code,
                        reason: event.reason(),
                    }))),
                };
                let _ = tx.unbounded_send(frame);
            })
        };
        let error = Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| {
            let _ = tx.unbounded_send(Err(failure("WebSocket error")));
        });
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        socket.set_onerror(Some(error.as_ref().unchecked_ref()));
        let listeners = Listeners {
            socket: socket.clone(),
            _message: message,
            _close: close,
            _error: error,
        };

        let incoming =
            futures_util::stream::unfold((rx, listeners), |(mut rx, listeners)| async move {
                let item = rx.next().await?;
                if matches!(item, Ok(Frame::Close(_)) | Err(_)) {
                    rx.close();
                }
                Some((item, (rx, listeners)))
            });
        let outgoing =
            futures_util::sink::unfold(SendWrapper::new(socket), |socket, frame: Frame| {
                let result = match &frame {
                    Frame::Data(Message::Text(text)) => socket.send_with_str(text),
                    // workerd sends asynchronously without copying a borrowed
                    // WASM view. Keep the payload in a JS-owned buffer.
                    Frame::Data(Message::Binary(bytes)) => {
                        socket.send_with_array_buffer(&Uint8Array::from(bytes.as_ref()).buffer())
                    }
                    Frame::Close(Some(close)) => {
                        socket.close_with_code_and_reason(close.code, &close.reason)
                    }
                    Frame::Close(None) => socket.close(),
                };
                ready(result.map(|()| socket).map_err(stream_error))
            });
        Ok(Socket {
            incoming: Box::pin(SendWrapper::new(incoming)),
            outgoing: Box::pin(outgoing),
        })
    }
}
