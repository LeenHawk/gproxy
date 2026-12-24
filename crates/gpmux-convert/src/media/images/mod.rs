//! OpenAI image generation and editing through Gemini generateContent.
mod mask;
mod request;
mod response;

use super::{Result, gemini_model};
use crate::{
    Context, ConversionError, Reply,
    family::{collect, error, json_request, parse},
};
use gpmux_protocol::{
    Operation, OperationKind::EditImage, gemini as g, openai::images as o, transport::Request,
};
use request::Job;
use response::Images;

pub(super) async fn prepare<C: Context>(
    cx: &mut C,
    source: Operation,
    target: Operation,
    request: Request,
) -> std::result::Result<(Request, Reply), C::Error> {
    let turn = cx.turn();
    let report = &turn.applied;
    let edit = source.kind() == EditImage;
    let job = if edit {
        Job::edit(request, turn.limit, report).await?
    } else {
        Job::create(&request, report)?
    };
    let path = gemini_model(turn.model.as_deref(), "generateContent")?;
    let count = job.count;
    let stream = job.stream;
    let background = job.background;
    let body = job.encode();
    // Gemini generates one image per call. The replies of the first calls are
    // complete, the last one is the main request.
    let mut images = Images::default();
    for _ in 1..count {
        let request = json_request(path.as_str(), &body)?;
        let response = cx
            .exchange(crate::Step::Part("image"), target, request)
            .await?;
        if !response.status.is_success() {
            return Err(error("n", "the upstream refused one of the images").into());
        }
        let reply: g::GenerateContentResponseBody = parse(&response.body)?;
        images.push(reply, report)?;
    }
    let request = json_request(path.as_str(), &body)?;
    let model = turn.client_model.or(turn.model);
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let reply: g::GenerateContentResponseBody = parse(&response.body)?;
        images.push(reply, &turn.applied)?;
        if stream {
            images.stream(response, edit, background)
        } else {
            images.complete(response, model)
        }
    });
    Ok((request, reply))
}
