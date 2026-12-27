//! Native stream events to IR events, one decoder per upstream protocol.
mod chat;
mod claude;
mod gemini;
mod responses;

use super::{
    native::{Context, Result},
    track,
};
use gyrcora_ir::generation::EventBody;
use gyrcora_protocol::Dialect;

pub trait Decode: Send {
    /// Events already in `out` stay valid when this fails.
    fn event(&mut self, data: &[u8], out: &mut Vec<EventBody>, cx: &mut Context) -> Result<()>;

    /// Called at `[DONE]` and at the end of the body. Leaves `out` without a terminal
    /// event if the upstream stopped early.
    fn end(&mut self, _out: &mut Vec<EventBody>, _cx: &mut Context) -> Result<()> {
        Ok(())
    }
}

pub fn new(upstream: Dialect) -> Result<Box<dyn Decode>> {
    Ok(match upstream {
        Dialect::OpenAiChat => Box::new(chat::Decoder::default()),
        Dialect::OpenAiResponses => Box::new(responses::Decoder::default()),
        Dialect::Claude => Box::new(claude::Decoder::new()),
        Dialect::Gemini => Box::new(gemini::Decoder::default()),
        Dialect::OpenAi => return Err(super::error("dialect", "not a generation protocol")),
    })
}
