//! Spoken sessions between OpenAI Realtime and Gemini Live.
//!
//! The bridge owns one conversation. It keeps identifiers, the open turn and
//! the transcripts that an event has to repeat, but no audio. The engine
//! meters and authorizes the native frames on the inner socket.
//!
//! OpenAI Live is not selected. The protocol crate does not define its media
//! events, and a guessed frame would only look like a working session.
mod gemini;
mod link;
mod pcm;
mod realtime;

use crate::{
    ConversionError,
    family::{error, openai_voice},
};
use gyrcora_protocol::{
    DuplexOperation, Operation,
    operation::{gemini::Live, openai::Realtime},
    transport::{Handshake, Socket},
};
use http::{HeaderMap, Method};

const REALTIME: Operation = Realtime::OPERATION;
const LIVE: Operation = Live::OPERATION;
const LIVE_PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

pub(super) fn select(source: Operation, supported: &[Operation]) -> Option<Operation> {
    let target = match source {
        REALTIME => LIVE,
        LIVE => REALTIME,
        _ => return None,
    };
    supported.contains(&target).then_some(target)
}

/// Client headers and credentials are left behind. The channel adds its own.
pub fn handshake(
    source: Operation,
    target: Operation,
    model: &str,
    input: Handshake,
) -> Result<Handshake, ConversionError> {
    if model.is_empty() {
        return Err(error("model", "required before the session starts"));
    }
    let query = match (source, target) {
        (REALTIME, LIVE) => {
            let query = input.query.unwrap_or_default();
            for (name, value) in form_urlencoded::parse(query.as_bytes()) {
                if name == "call_id" || name == "intent" && value != "realtime" {
                    return Err(error(&name, "not available for the selected upstream"));
                }
            }
            None
        }
        (LIVE, REALTIME) => Some(
            form_urlencoded::Serializer::new(String::new())
                .append_pair("model", model)
                .finish(),
        ),
        _ => return Err(unsupported()),
    };
    let path = if target == LIVE {
        LIVE_PATH
    } else {
        "/v1/realtime"
    };
    Ok(Handshake {
        method: Method::GET,
        path: path.into(),
        query,
        headers: HeaderMap::new(),
        body: (),
    })
}

/// The client side speaks `source`. Both halves of the result have to be
/// polled concurrently. `limit` bounds one frame and the text kept for a turn.
pub fn bridge(
    source: Operation,
    target: Operation,
    public_model: &str,
    native_model: &str,
    socket: Socket,
    limit: usize,
) -> Result<Socket, ConversionError> {
    let models = Models {
        public: bare(public_model).to_owned(),
        native: bare(native_model).to_owned(),
    };
    match (source, target) {
        (REALTIME, LIVE) => Ok(link::connect(
            realtime::Session::new(models, limit),
            socket,
            limit,
        )),
        (LIVE, REALTIME) => Ok(link::connect(gemini::Session::new(models), socket, limit)),
        _ => Err(unsupported()),
    }
}

fn unsupported() -> ConversionError {
    error("operation", "no conversion between these sessions")
}

fn bare(model: &str) -> &str {
    model.strip_prefix("models/").unwrap_or(model)
}

struct Models {
    /// Empty if the client is the first to name one.
    public: String,
    native: String,
}

impl Models {
    /// The connection is already bound, so a client can only repeat its model.
    fn check(&self, model: &str) -> Result<(), ConversionError> {
        let model = bare(model);
        if model == self.native || model == self.public || self.public.is_empty() {
            Ok(())
        } else {
            Err(error("model", "differs from the model of this connection"))
        }
    }

    fn shown(&self) -> &str {
        if self.public.is_empty() {
            &self.native
        } else {
            &self.public
        }
    }
}

/// The MIME type and the payload of an inline image.
fn data_url(url: &str) -> Option<(&str, &str)> {
    url.strip_prefix("data:")?.split_once(";base64,")
}
