//! Unwrapping the Code Assist envelope out of a delivered response stream.
//!
//! The upstream answers `:streamGenerateContent?alt=sse` with SSE whose every
//! `data:` payload is `{"response": {...}}`; the channel declares Gemini as
//! its native dialect, so each payload is re-emitted as the bare Gemini
//! chunk before the host or the client ever sees it (v3
//! `shared/code_assist/stream.rs`, which did the same inside a
//! `StreamDecoder`). Framing and event ordering are preserved; only the JSON
//! nesting changes.

use super::{invalid_response, normalize_content, unwrap_value};
use futures_util::{StreamExt, stream};
use gproxy_protocol::HttpBody;
use gproxy_protocol::codec::{SseDecoder, SseEncoder, SseEvent, SseFrame};
use gproxy_protocol::connection::{ByteStream, Bytes, TransportError};
use gproxy_upstream::UpstreamError;
use serde_json::Value;
use std::collections::VecDeque;

struct Codec {
    hidden: Option<&'static str>,
    decoder: SseDecoder,
    encoder: SseEncoder,
}

impl Codec {
    fn new(hidden: Option<&'static str>) -> Self {
        Self {
            hidden,
            decoder: SseDecoder::new(crate::channel::UNBOUNDED),
            encoder: SseEncoder::new(crate::channel::UNBOUNDED),
        }
    }

    fn emit(&mut self, frames: Vec<SseFrame>) -> Result<Vec<Bytes>, UpstreamError> {
        let mut output = Vec::with_capacity(frames.len());
        for frame in frames {
            let bytes = match frame {
                SseFrame::Done => self.encoder.done(),
                SseFrame::Event(event) => {
                    let value: Value = serde_json::from_str(&event.data).map_err(|error| {
                        invalid_response(format!("Code Assist SSE payload JSON: {error}"))
                    })?;
                    let mut inner = unwrap_value(&value).clone();
                    normalize_content(&mut inner, self.hidden);
                    let data = serde_json::to_string(&inner)
                        .map_err(|error| invalid_response(error.to_string()))?;
                    self.encoder.event(&SseEvent { data, ..event })
                }
            }
            .map_err(|error| invalid_response(error.to_string()))?;
            output.push(bytes);
        }
        Ok(output)
    }

    fn push(&mut self, chunk: &[u8]) -> Result<Vec<Bytes>, UpstreamError> {
        let frames = self
            .decoder
            .push(chunk)
            .map_err(|error| invalid_response(error.to_string()))?;
        self.emit(frames)
    }

    fn finish(&mut self) -> Result<Vec<Bytes>, UpstreamError> {
        let frames = self
            .decoder
            .finish()
            .map_err(|error| invalid_response(error.to_string()))?;
        self.emit(frames)
    }
}

/// Re-emit an SSE body with every payload unwrapped. A buffered body is
/// treated as a single chunk, so a stream the host already collected keeps
/// working.
pub(crate) fn unwrap_sse(body: HttpBody, hidden: Option<&'static str>) -> HttpBody {
    let upstream: ByteStream = match body {
        HttpBody::Stream(stream) => stream,
        HttpBody::Bytes(bytes) => Box::pin(stream::once(async move { Ok(bytes) })),
    };
    let state = (
        upstream,
        Codec::new(hidden),
        VecDeque::<Result<Bytes, TransportError>>::new(),
        false,
    );
    HttpBody::Stream(Box::pin(stream::unfold(
        state,
        |(mut upstream, mut codec, mut queue, mut ended)| async move {
            loop {
                if let Some(next) = queue.pop_front() {
                    return Some((next, (upstream, codec, queue, ended)));
                }
                if ended {
                    return None;
                }
                let result = match upstream.next().await {
                    Some(Ok(bytes)) => codec.push(&bytes),
                    Some(Err(error)) => {
                        ended = true;
                        queue.push_back(Err(error));
                        continue;
                    }
                    None => {
                        ended = true;
                        codec.finish()
                    }
                };
                match result {
                    Ok(bytes) => queue.extend(bytes.into_iter().map(Ok)),
                    Err(error) => {
                        ended = true;
                        queue.push_back(Err(Box::new(error)));
                    }
                }
            }
        },
    )))
}
