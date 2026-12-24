//! Convert one exchange between native protocols through a shared IR.
//! The engine selects the upstream and owns I/O, retries and settlement. A
//! conversion decides alone how each field is mapped.
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod codec;
pub mod generation;
pub mod mapping;
pub mod state;

pub use generation::Reply;
pub use mapping::{Action, Applied, ConversionError, Mapping};

use gpmux_protocol::{
    Dialect, HttpOperation, Operation,
    operation::{claude::Messages, gemini, openai},
    transport::{Request, Response},
};
use state::Turn;
use std::future::Future;

const CHAT: Operation = openai::ChatCompletion::OPERATION;
const RESPONSES: Operation = openai::Responses::OPERATION;
const CLAUDE: Operation = Messages::OPERATION;
const GEMINI: Operation = gemini::GenerateContent::OPERATION;

/// What the executor provides for one attempt on the selected target.
pub trait Context: Send {
    type Error: From<ConversionError>;

    fn turn(&self) -> Turn;

    /// Run a prerequisite on the same target, within the attempt's deadline and
    /// call budget. The complete reply is returned once it has been settled.
    fn exchange(
        &mut self,
        step: &str,
        operation: Operation,
        request: Request,
    ) -> impl Future<Output = Result<Response, Self::Error>> + Send;
}

/// The one way to serve a source operation with a different native operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Converter {
    source: Operation,
    target: Operation,
}

impl Converter {
    /// The choice depends only on what the target supports, never on the request.
    pub fn select(source: Operation, supported: &[Operation]) -> Option<Self> {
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
        let target = order.into_iter().find(|o| supported.contains(o))?;
        Some(Self { source, target })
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
        let turn = context.turn();
        Ok(generation::prepare(
            self.source,
            self.target,
            request,
            turn,
        )?)
    }
}
