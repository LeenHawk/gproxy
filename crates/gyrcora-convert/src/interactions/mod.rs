//! Gemini Interactions to and from the four generation protocols.
//!
//! Interactions belongs to the Gemini dialect: signatures, tool names and call IDs follow
//! the same rules, because both operations share a backend. Its documents and events do
//! not. Only those are defined here. Everything between them is the generation pipeline.
mod content;
mod request;
mod response;
mod steps;
mod stream;
mod tools;
pub(crate) use response::envelope;

use crate::{
    CHAT, CLAUDE, ConversionError, GEMINI, RESPONSES, Reply, family,
    generation::{self, Wire, Wires},
};
use gyrcora_protocol::{
    HttpOperation, Operation, operation::gemini::CreateInteraction, transport::Request,
};

const INTERACTIONS: Operation = CreateInteraction::OPERATION;

static WIRE: Wire = Wire {
    path: "/v1beta/interactions",
    response_id: "interaction_",
    decode_request: request::decode,
    encode_request: request::encode,
    decode_response: response::decode,
    encode_response: response::encode,
    decoder: || Box::new(stream::Decoder::default()),
    encoder: || Box::new(stream::Encoder::default()),
};

type Result<T> = std::result::Result<T, ConversionError>;

pub(crate) fn select(source: Operation, supported: &[Operation]) -> Option<Operation> {
    if source == INTERACTIONS {
        return family::pick(supported, &[GEMINI, RESPONSES, CLAUDE, CHAT]);
    }
    if [CHAT, RESPONSES, CLAUDE, GEMINI].contains(&source) {
        return family::pick(supported, &[INTERACTIONS]);
    }
    None
}

pub(crate) async fn prepare<C: crate::Context>(
    cx: &mut C,
    source: Operation,
    target: Operation,
    request: Request,
    requirements: generation::Requirements,
) -> std::result::Result<(Request, Reply), C::Error> {
    let side = |operation| (operation == INTERACTIONS).then_some(&WIRE);
    let wires = Wires {
        requirements,
        client: side(source),
        upstream: side(target),
    };
    let (request, reply) = generation::prepare_with(wires, source, target, request, cx.turn())?;
    Ok((request, reply.into()))
}
