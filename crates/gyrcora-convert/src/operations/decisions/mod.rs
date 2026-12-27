//! Decisions between OpenAI and Gemini. OpenAI keeps the questions in a list, Gemini
//! in a map. The request mapping returns a plan, which gives every answer back under
//! the client's name, order and option values.
mod gemini;
mod openai;

use super::{Result, native_model};
use crate::{
    Reply,
    family::{collect, json_request, json_response, parse},
    state::Turn,
};
use gyrcora_protocol::{
    Dialect, Operation, gemini::decisions as g, openai::decisions as o, transport::Request,
};

pub(super) fn prepare(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    if source.dialect() == Dialect::OpenAi {
        let body: o::CreateDecisionRequestBody = parse(&request.body)?;
        let shown = turn.client_model.clone().unwrap_or(body.model.clone());
        let model = native_model(&turn, Some(body.model.clone()))?;
        let (body, plan) = openai::request(body, model, &turn.applied)?;
        let native = json_request("/v1beta/decisions", &body)?;
        let reply = Reply::new(source, move |response| async move {
            let response = collect(response, turn.limit).await?;
            let answers = parse(&response.body)?;
            let body = openai::response(answers, plan, shown, &turn.applied)?;
            json_response(response, &body)
        });
        Ok((native, reply))
    } else {
        debug_assert_eq!(target.dialect(), Dialect::OpenAi);
        let body: g::CreateDecisionRequestBody = parse(&request.body)?;
        let model = native_model(&turn, Some(body.model.clone()))?;
        let (body, plan) = gemini::request(body, model, &turn.applied)?;
        let native = json_request("/v1/decisions", &body)?;
        let reply = Reply::new(source, move |response| async move {
            let response = collect(response, turn.limit).await?;
            let body = gemini::response(parse(&response.body)?, plan)?;
            json_response(response, &body)
        });
        Ok((native, reply))
    }
}
