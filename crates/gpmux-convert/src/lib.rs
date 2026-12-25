//! Convert operations between native protocols. Generation shares an IR.
//! Other families map their own data and can call the executor for intermediate results.
//! The engine selects the upstream and owns I/O, retries and settlement. A
//! conversion decides alone how each field is mapped.
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod codec;
pub mod duplex;
pub mod generation;
pub mod mapping;
pub mod state;

mod audio;
mod family;
mod interactions;
pub mod media;
mod operations;
mod reply;
mod responses_socket;

pub use reply::Reply;

/// File references in a Gemini URI, resource name or external envelope
/// identify the same stored file. Use this for ownership keys only.
pub fn file_id(reference: &str) -> &str {
    media::files::bare(reference)
}

/// A converted video ID is a client representation, not proof of ownership.
/// Resolve its native operation for the caller-scoped credential lookup.
pub fn video_operation(id: &str) -> Option<String> {
    media::video::Job::parse(id).ok().map(|job| job.operation)
}
pub use mapping::{Action, Applied, ConversionError, Mapping};
pub use operations::{answer as count_reply, prompt};

use gpmux_protocol::{
    Dialect, DuplexOperation, HttpOperation, Operation, Transport,
    operation::{claude::Messages, gemini, openai},
    transport::{Request, Response},
};
use state::Turn;
use std::future::Future;

const SOCKET: Operation = openai::ResponsesWebSocket::OPERATION;
const CHAT: Operation = openai::ChatCompletion::OPERATION;
const RESPONSES: Operation = openai::Responses::OPERATION;
const CLAUDE: Operation = Messages::OPERATION;
const GEMINI: Operation = gemini::GenerateContent::OPERATION;

/// Only parts of the delivered result contribute usage to the caller's sale.
/// Prerequisites such as looking up a video are settled as upstream cost only.
#[derive(Debug, Clone, Copy)]
pub enum Step<'a> {
    Lookup(&'a str),
    Part(&'a str),
}

/// What the executor provides for one attempt on the selected target.
pub trait Context: Send {
    type Error: From<ConversionError>;

    fn turn(&self) -> Turn;

    /// Run a prerequisite on the same target, within the attempt's deadline and
    /// call budget. The complete reply is returned once it has been settled.
    fn exchange(
        &mut self,
        step: Step<'_>,
        operation: Operation,
        request: Request,
    ) -> impl Future<Output = Result<Response, Self::Error>> + Send;
}

/// The one way to serve a source operation with a different native operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Generation,
    Operations,
    Media,
    Interactions,
    ResponsesSocket,
    Audio,
    Duplex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Converter {
    requirements: generation::Requirements,
    family: Family,
    source: Operation,
    target: Operation,
}

impl Converter {
    /// The choice depends only on what the target supports, never on the request.
    pub fn select(source: Operation, supported: &[Operation]) -> Option<Self> {
        if supported.contains(&source) {
            return None;
        }
        Self::fallback(source, supported, true)
    }

    /// The engine has already checked for native support. A channel may
    /// advertise sockets even if this host registered only an HTTP client.
    pub fn fallback(source: Operation, supported: &[Operation], sockets: bool) -> Option<Self> {
        let select = |family, target| Self {
            requirements: Default::default(),
            family,
            source,
            target,
        };
        if source.transport() == Transport::WebSocket {
            return sockets
                .then(|| duplex::select(source, supported))
                .flatten()
                .map(|target| select(Family::Duplex, target));
        }
        if source == RESPONSES && sockets && supported.contains(&SOCKET) {
            return Some(select(Family::ResponsesSocket, SOCKET));
        }
        if let Some(target) = Self::generation(source, supported) {
            return Some(select(Family::Generation, target));
        }
        if sockets && matches!(source, CLAUDE | GEMINI | CHAT) && supported.contains(&SOCKET) {
            return Some(select(Family::Generation, SOCKET));
        }
        if let Some(target) = interactions::select(source, supported) {
            return Some(select(Family::Interactions, target));
        }
        if sockets && source == gemini::CreateInteraction::OPERATION && supported.contains(&SOCKET)
        {
            return Some(select(Family::Interactions, SOCKET));
        }
        if let Some(target) = operations::select(source, supported) {
            return Some(select(Family::Operations, target));
        }
        if let Some(target) = audio::select(source, supported) {
            return Some(select(Family::Audio, target));
        }
        media::select(source, supported).map(|target| select(Family::Media, target))
    }

    fn generation(source: Operation, supported: &[Operation]) -> Option<Operation> {
        // Prefer the protocol that expresses the most of the source.
        let order = if source == CHAT {
            [RESPONSES, CLAUDE, GEMINI]
        } else if source == RESPONSES {
            [CLAUDE, CHAT, GEMINI]
        } else if source == CLAUDE || source == GEMINI {
            let other = if source == CLAUDE { GEMINI } else { CLAUDE };
            [RESPONSES, other, CHAT]
        } else {
            return None;
        };
        family::pick(supported, &order)
    }

    /// A restricted channel may need the generation mapping even for its
    /// own dialect, e.g. collecting a stream for an ordinary HTTP response.
    pub fn adapt_generation(operation: Operation, requirements: generation::Requirements) -> Self {
        Self {
            family: Family::Generation,
            source: operation,
            target: operation,
            requirements,
        }
    }

    pub fn with_requirements(mut self, requirements: generation::Requirements) -> Self {
        self.requirements = requirements;
        self
    }

    /// Native Chat only needs a tool mapping when the request actually uses
    /// free-text tools. Keep vendor-specific fields on all other requests.
    pub fn native_unchanged(self, request: &Request) -> bool {
        if self.source != CHAT || self.target != CHAT || self.requirements.stream_only {
            return false;
        }
        let gpmux_protocol::transport::Body::Complete(data) = &request.body else {
            return false;
        };
        #[derive(serde::Deserialize)]
        struct Tool {
            #[serde(rename = "type")]
            kind: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Message {
            tool_calls: Option<Vec<Tool>>,
        }
        #[derive(serde::Deserialize)]
        struct Chat {
            tools: Option<Vec<Tool>>,
            messages: Vec<Message>,
        }
        let Ok(chat) = serde_json::from_slice::<Chat>(data) else {
            return false;
        };
        let history = chat
            .messages
            .into_iter()
            .flat_map(|m| m.tool_calls.unwrap_or_default());
        !chat
            .tools
            .unwrap_or_default()
            .into_iter()
            .chain(history)
            .any(|tool| tool.kind.as_deref() == Some("custom"))
    }

    pub fn same_protocol_socket(self) -> bool {
        self.family == Family::ResponsesSocket
    }
    pub fn source(self) -> Dialect {
        self.source.dialect()
    }

    pub fn target(self) -> Operation {
        self.target
    }

    /// Return the native request and the mapping of its reply. The engine sends
    /// the request, so that it can still retry a refused one elsewhere.
    pub async fn convert<C: Context>(
        self,
        context: &mut C,
        request: Request,
    ) -> Result<(Request, Reply), C::Error> {
        let Self {
            requirements,
            source,
            target,
            family,
        } = self;
        match family {
            Family::Duplex => {
                Err(family::error("operation", "duplex conversion requires a socket").into())
            }
            Family::ResponsesSocket => {
                Ok(responses_socket::prepare(source, request, context.turn())?)
            }
            Family::Generation => {
                let (request, reply) =
                    generation::prepare(requirements, source, target, request, context.turn())?;
                Ok((request, reply.into()))
            }
            Family::Interactions => {
                interactions::prepare(context, source, target, request, requirements).await
            }
            Family::Audio => Ok(audio::prepare(source, request, context.turn()).await?),
            Family::Media => media::prepare(context, source, target, request).await,
            Family::Operations => operations::prepare(context, source, target, request).await,
        }
    }
}
