//! Count tokens on the gateway where no upstream of the model does.
use super::{Runtime, Session, records::json};
use crate::{
    Error, Route,
    api::invalid,
    convert,
    engine::access::Access,
    protocol::{Operation, OperationKind},
    transport::{Body, Request, Response},
};
use http::StatusCode;
use serde_json::value::RawValue;

/// The native model whose tokenizer counts for this caller.
pub(super) fn model<'a>(
    session: &'a Session,
    access: &Access<'_>,
    route: &Route,
) -> Option<&'a str> {
    if route.operation.kind() != OperationKind::CountTokens {
        return None;
    }
    let product = route.model.as_deref()?;
    let rt = &session.runtime;
    session.providers().find_map(|provider| {
        let table = rt.routes.get(&provider.id)?;
        provider
            .natives(product)
            .find(|model| {
                table.paths(Some(model)).local(route.operation)
                    && access.serves(&rt.router, &provider.id, model)
            })
            .map(String::as_str)
    })
}

/// `saved` holds the earlier turns that the request only refers to.
pub(super) fn text<'a>(
    operation: Operation,
    request: &Request,
    saved: impl Iterator<Item = &'a RawValue>,
) -> Result<String, Error> {
    let Body::Complete(body) = &request.body else {
        return Err(Error::Unavailable);
    };
    let read = |body: &[u8]| {
        convert::prompt(operation.dialect(), body)
            .map_err(|error| invalid(&error.field, &error.reason))
    };
    let text = read(body)?;
    let saved: Vec<_> = saved.collect();
    if saved.is_empty() {
        return Ok(text);
    }
    let earlier = serde_json::to_vec(&serde_json::json!({ "input": saved }))
        .map_err(|_| Error::Unavailable)?;
    Ok(format!("{}\n{text}", read(&earlier)?))
}

pub(super) async fn reply(
    rt: &Runtime,
    operation: Operation,
    model: &str,
    text: String,
) -> Result<Response, Error> {
    let count = rt
        .tokenizers
        .count(model, text)
        .await
        .map_err(|_| Error::Unavailable)?;
    let tokens = i64::try_from(count.tokens).map_err(|_| Error::Unavailable)?;
    json(
        StatusCode::OK,
        &convert::count_reply(operation.dialect(), tokens),
    )
}
