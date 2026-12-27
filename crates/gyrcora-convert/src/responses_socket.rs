//! The socket transport projects each native server message as one SSE event.
//! Keep native items intact for Responses clients. Other dialects use the
//! regular Responses event decoder.
use crate::{
    ConversionError, Reply, codec,
    family::{error, json_response, parse},
    state::Turn,
};
use futures_util::TryStreamExt;
use gyrcora_protocol::{
    Operation,
    transport::{Body, Request},
};
use http::StatusCode;
use serde::Deserialize;
use serde_json::Value;

pub(crate) fn prepare(
    source: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply), ConversionError> {
    #[derive(Deserialize)]
    struct Flags {
        #[serde(default)]
        stream: Option<bool>,
    }
    let flags: Flags = parse(&request.body)?;
    let reply = Reply::new(source, move |mut response| async move {
        if flags.stream == Some(true) {
            return Ok(response);
        }
        let body = std::mem::replace(&mut response.body, Body::Complete(Default::default()));
        let mut events = codec::events(body, turn.limit);
        // The transport ends the body at the terminal event. Read through
        // EOF so the native meter records a completed exchange.
        let mut terminal = None;
        while let Some(event) = events
            .try_next()
            .await
            .map_err(|e| error("response", e.to_string()))?
        {
            match event.name.as_deref() {
                Some("response.completed" | "response.incomplete" | "response.failed") => {
                    let mut value: Value = serde_json::from_slice(&event.data)
                        .map_err(|_| error("response", "invalid terminal event"))?;
                    let response_body = value
                        .get_mut("response")
                        .ok_or_else(|| error("response", "missing response object"))?;
                    terminal = Some(response_body.take())
                }
                Some("error") => {
                    let value: Value = serde_json::from_slice(&event.data)
                        .map_err(|_| error("error", "invalid error event"))?;
                    response.status = value["status"]
                        .as_u64()
                        .and_then(|v| u16::try_from(v).ok())
                        .and_then(|s| StatusCode::from_u16(s).ok())
                        .filter(|s| s.is_client_error() || s.is_server_error())
                        .unwrap_or(StatusCode::BAD_GATEWAY);
                    terminal = Some(value)
                }
                _ => {}
            }
        }
        let body = terminal.ok_or_else(|| error("response", "socket ended without a response"))?;
        json_response(response, &body)
    });
    Ok((request, reply))
}
