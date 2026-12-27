//! Streaming HTTP and WebSocket adapters for both hosts.
use axum::{
    body::Body,
    extract::ws::{CloseFrame, Message as Ws, WebSocket, WebSocketUpgrade},
    http::StatusCode,
    response::Response,
};
use futures_util::{
    SinkExt, StreamExt,
    future::{Either, select},
};
use gyrcora::{
    Connection,
    transport::{self, Close, Frame, Message, Socket, StreamError},
};

pub fn incoming(body: Body) -> transport::Body {
    let stream = body
        .into_data_stream()
        .map(|item| item.map_err(client_error));
    transport::Body::Stream(Box::pin(stream))
}

/// Ends with an error after `limit` bytes.
pub(crate) fn limited(body: Body, limit: usize) -> transport::Body {
    let mut room = limit;
    let stream = body.into_data_stream().map(move |item| {
        let bytes = item.map_err(client_error)?;
        room = room
            .checked_sub(bytes.len())
            .ok_or_else(|| StreamError::Client("file exceeds the upload limit".into()))?;
        Ok(bytes)
    });
    transport::Body::Stream(Box::pin(stream))
}

pub fn outgoing(body: transport::Body) -> Body {
    match body {
        transport::Body::Complete(bytes) => Body::from(bytes),
        transport::Body::Stream(stream) => Body::from_stream(stream),
    }
}

fn client_error(error: axum::Error) -> StreamError {
    StreamError::Client(error.to_string())
}

/// Negotiate the selected subprotocol before accepting the downstream upgrade.
/// The host observes session completion even when a conversion fails mid-stream.
pub fn upgrade(
    mut ws: WebSocketUpgrade,
    connection: Connection,
    finished: impl FnOnce(Result<(), StreamError>) + Send + 'static,
) -> Result<Response, StatusCode> {
    if let Some(protocol) = connection.subprotocol {
        ws = ws.protocols([protocol]);
        if ws.selected_protocol().is_none() {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(ws.on_upgrade(move |client| async move {
        finished(relay(client, connection.socket).await);
    }))
}

async fn relay(client: WebSocket, socket: Socket) -> Result<(), StreamError> {
    let (mut tx, mut rx) = client.split();
    let Socket {
        mut incoming,
        mut outgoing,
    } = socket;

    let upload = async {
        while let Some(item) = rx.next().await {
            let message = match item.map_err(client_error)? {
                Ws::Text(text) => Message::Text(text.to_string()),
                Ws::Binary(bytes) => Message::Binary(bytes),
                Ws::Ping(_) | Ws::Pong(_) => continue,
                Ws::Close(close) => {
                    return outgoing
                        .send(Frame::Close(close.map(|c| Close {
                            code: c.code,
                            reason: c.reason.to_string(),
                        })))
                        .await;
                }
            };
            outgoing.send(Frame::Data(message)).await?;
        }
        outgoing.close().await
    };
    let download = async {
        while let Some(item) = incoming.next().await {
            let message = match item? {
                Frame::Data(Message::Text(text)) => Ws::Text(text.into()),
                Frame::Data(Message::Binary(bytes)) => Ws::Binary(bytes),
                Frame::Close(close) => {
                    return tx
                        .send(Ws::Close(close.map(|c| CloseFrame {
                            code: c.code,
                            reason: c.reason.into(),
                        })))
                        .await
                        .map_err(client_error);
                }
            };
            tx.send(message).await.map_err(client_error)?;
        }
        tx.close().await.map_err(client_error)
    };
    // End both directions together. Dropping the other future cancels pending I/O.
    match select(std::pin::pin!(upload), std::pin::pin!(download)).await {
        Either::Left((result, _)) | Either::Right((result, _)) => result,
    }
}
