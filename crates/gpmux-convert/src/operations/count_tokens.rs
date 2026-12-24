//! Token counting reuses the generation mapping, so the target counts what it would
//! receive. The typed body then keeps only the fields the endpoint declares.
use super::{Result, bare, native_model, versioned};
use crate::{
    Reply,
    family::{collect, error, json_request, json_response, parse, segment},
    generation::request::{decode, encode, mcp},
    state::Turn,
};
use gpmux_ir::generation::{Field, Input, ItemBody, Sampling};
use gpmux_protocol::{
    Dialect, Operation, Rest,
    claude::count_tokens as c,
    gemini::count_tokens as g,
    openai::count_tokens as o,
    transport::{Body, Request},
};
use http::HeaderValue;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

pub(super) fn prepare(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let client = source.dialect();
    let mut report = turn.applied.clone();
    let body: Map<String, Value> = parse(&request.body)?;
    let body = match client {
        Dialect::Gemini => embedded(body)?,
        _ => body,
    };
    let mut input = decode(client, body.into(), &mut report)?;
    let model = native_model(&turn, input.model.take())?;
    input.model = Some(model.clone());
    if matches!(input.context.edits, Field::Value(_)) {
        report.loss(
            "context_management",
            "counted before the edits, which the target does not have",
        );
    }
    let mut input = countable(input);
    if let Field::Value(items) = &mut input.items {
        items.retain(|item| !matches!(item.body, ItemBody::CompactionTrigger));
    }
    let native = if target.dialect() == Dialect::OpenAiResponses {
        let body = encode(Dialect::OpenAiResponses, input, &mut report)?;
        let mut body: o::CountTokensRequestBody = declared(body)?;
        body.rest.clear();
        json_request("/v1/responses/input_tokens", &body)?
    } else if target.dialect() == Dialect::Claude {
        if !matches!(input.sampling.max_output_tokens, Field::Value(_)) {
            // Bounds the thinking budget. The count request itself has no limit.
            input.sampling.max_output_tokens = Field::Value(32_768);
        }
        let body = encode(Dialect::Claude, input, &mut report)?;
        let connector = mcp::is_used(&body);
        let mut body: c::CountTokensRequestBody = declared(body)?;
        body.rest.clear();
        let mut request = json_request("/v1/messages/count_tokens", &body)?;
        if connector {
            let beta = HeaderValue::from_static(mcp::BETA);
            request.headers.insert("anthropic-beta", beta);
        }
        request
    } else {
        let model = bare(&model);
        let mut body = encode(Dialect::Gemini, input, &mut report)?;
        body["model"] = format!("models/{model}").into();
        let mut inner: gpmux_protocol::gemini::EmbeddedGenerateContentRequest = declared(body)?;
        inner.rest.clear();
        let body = g::CountTokensRequestBody {
            contents: None,
            generate_content_request: Some(inner),
            rest: Rest::new(),
        };
        json_request(
            format!("/v1beta/models/{}:countTokens", segment(model)),
            &body,
        )?
    };

    let upstream = target.dialect();
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let count = tokens(upstream, &response.body, &turn.applied)?;
        match client {
            Dialect::Claude => json_response(
                response,
                &c::CountTokensResponseBody {
                    context_management: None,
                    input_tokens: count,
                    rest: Rest::new(),
                },
            ),
            Dialect::Gemini => json_response(
                response,
                &g::CountTokensResponseBody {
                    total_tokens: Some(count),
                    ..
                },
            ),
            _ => json_response(
                response,
                &o::CountTokensResponseBody {
                    input_tokens: count,
                    object: o::CountTokensObject::ResponseInputTokens,
                    rest: Rest::new(),
                },
            ),
        }
    });
    Ok((versioned(native, target), reply))
}

/// Gemini counts bare contents or a whole request.
fn embedded(mut body: Map<String, Value>) -> Result<Map<String, Value>> {
    let whole = body
        .remove("generateContentRequest")
        .or_else(|| body.remove("generate_content_request"));
    match whole {
        None => Ok(body),
        Some(_) if body.contains_key("contents") => Err(error(
            "contents",
            "cannot be combined with generateContentRequest",
        )),
        Some(Value::Object(mut whole)) => {
            // The path selects the model.
            whole.remove("model");
            Ok(whole)
        }
        Some(_) => Err(error("generateContentRequest", "expected an object")),
    }
}

/// Controls of the output and of its delivery do not change the prompt.
fn countable(input: Input) -> Input {
    let mut context = input.context;
    context.edits = Field::Absent;
    Input {
        context,
        sampling: Sampling {
            max_output_tokens: input.sampling.max_output_tokens,
            max_completion_tokens: input.sampling.max_completion_tokens,
            ..Sampling::default()
        },
        safety: Vec::new(),
        stream: Field::Absent,
        stream_options: Field::Absent,
        background: Field::Absent,
        store: Field::Absent,
        service_tier: Field::Absent,
        user: Field::Absent,
        safety_identifier: Field::Absent,
        metadata: Field::Absent,
        max_tool_calls: Field::Absent,
        ..input
    }
}

fn declared<T: DeserializeOwned>(body: Value) -> Result<T> {
    serde_json::from_value(body).map_err(|_| {
        error(
            "body",
            "the converted prompt does not fit the count request",
        )
    })
}

fn tokens(upstream: Dialect, body: &Body, report: &crate::Applied) -> Result<i64> {
    let count = if upstream == Dialect::OpenAiResponses {
        parse::<o::CountTokensResponseBody>(body)?.input_tokens
    } else if upstream == Dialect::Claude {
        parse::<c::CountTokensResponseBody>(body)?.input_tokens
    } else {
        let body: g::CountTokensResponseBody = parse(body)?;
        if body.cached_content_token_count.is_some() || body.prompt_tokens_details.is_some() {
            report.loss("promptTokensDetails", "the client only has a total");
        }
        body.total_tokens
            .ok_or_else(|| error("totalTokens", "the upstream did not return a count"))?
    };
    if count < 0 {
        return Err(error(
            "input_tokens",
            "the upstream returned a negative count",
        ));
    }
    Ok(count)
}
