//! One HTTP generation over one native Responses socket. This is the inverse
//! of the long-lived client bridge. The normal HTTP meter consumes the SSE
//! projection before the caller's response mapping runs.
use super::{Endpoint, Target, endpoint::SendRequest};
use crate::{
    Error,
    channel::Failure,
    engine::Capture,
    transport::{Body, Frame, Handshake, Message, Request, Response, StreamError},
};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt, stream};
use http::{HeaderValue, Method, StatusCode, header};
use serde_json::Value;

pub(super) fn prepare(
    endpoint: &dyn Endpoint,
    target: &Target,
    request: Request,
    log: Option<Capture>,
    limit: usize,
) -> Result<SendRequest, Error> {
    let Body::Complete(bytes) = request.body else {
        return Err(crate::api::invalid("body", "expected a Responses document"));
    };
    let mut event: Value = serde_json::from_slice(&bytes)
        .map_err(|_| crate::api::invalid("body", "invalid Responses request"))?;
    let fields = event
        .as_object_mut()
        .ok_or_else(|| crate::api::invalid("body", "expected a Responses object"))?;
    fields.remove("stream");
    fields.remove("stream_options");
    fields.insert("type".into(), "response.create".into());
    let mut headers = request.headers;
    for name in [
        header::ACCEPT,
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_ENCODING,
        header::TRANSFER_ENCODING,
    ] {
        headers.remove(name);
    }
    let connect = endpoint
        .handshake(
            target,
            Handshake {
                method: Method::GET,
                path: request.path,
                query: request.query,
                headers,
                body: (),
            },
            log,
        )
        .map_err(Error::Upstream)?;
    Ok(Box::pin(async move {
        let mut socket = connect.await?.socket;
        socket
            .outgoing
            .send(Frame::Data(Message::Text(event.to_string())))
            .await
            .map_err(|e| Failure::Transport(e.to_string()))?;
        let body = stream::try_unfold(Some(socket), move |socket| async move {
            let Some(mut socket) = socket else {
                return Ok(None);
            };
            let message = match socket.incoming.next().await.transpose()? {
                Some(Frame::Data(Message::Text(text))) => Bytes::from(text),
                Some(Frame::Data(Message::Binary(bytes))) => bytes,
                _ => {
                    return Err(StreamError::Upstream(
                        "Responses socket closed before the terminal event".into(),
                    ));
                }
            };
            if message.len() > limit {
                return Err(StreamError::Upstream(
                    "Responses event exceeds document limit".into(),
                ));
            }
            let event: Value = serde_json::from_slice(&message)
                .map_err(|_| StreamError::Upstream("invalid Responses event".into()))?;
            let name = event["type"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
                })
                .ok_or_else(|| StreamError::Upstream("missing Responses event type".into()))?;
            let terminal = matches!(
                name,
                "response.completed" | "response.incomplete" | "response.failed" | "error"
            );
            let data = format!("event: {name}\ndata: {event}\n\n");
            Ok(Some((Bytes::from(data), (!terminal).then_some(socket))))
        });
        let mut headers = http::HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        );
        Ok(Response {
            status: StatusCode::OK,
            headers,
            body: Body::Stream(Box::pin(body)),
        })
    }))
}
