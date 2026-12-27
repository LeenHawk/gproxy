//! Model directories. Every page is mapped on its own, and the cursor of the target
//! becomes the cursor of the client.
mod decode;
mod encode;

use super::{Result, bare, versioned};
use crate::{
    Applied, Reply,
    family::{collect, error, json_response, parse, request, segment},
    state::Turn,
};
use gyrcora_protocol::{
    Dialect, Operation,
    openai::models::ModelReasoningEffort as Effort,
    transport::{Body, Request},
};
use http::Method;

/// What the three directories know about a model.
#[derive(Default)]
struct Model {
    id: String,
    name: Option<String>,
    description: Option<String>,
    created: Option<i64>,
    owner: Option<String>,
    input_limit: Option<i64>,
    output_limit: Option<i64>,
    thinking: Option<bool>,
    efforts: Option<Vec<Effort>>,
    images: Option<bool>,
    methods: Option<Vec<String>>,
    base: String,
    version: String,
    retires: Option<i64>,
}

struct Listing {
    models: Vec<Model>,
    /// The cursor of the next page.
    next: Option<String>,
}

/// The part of the directory a client asked for.
#[derive(Default)]
struct Window {
    after: Option<String>,
    limit: Option<usize>,
}

/// The largest page of Claude and Gemini.
const PAGE: usize = 1000;

fn window(source: Dialect, query: &str, report: &Applied) -> Result<Window> {
    let mut window = Window::default();
    for (name, value) in form_urlencoded::parse(query.as_bytes()) {
        match (source, &*name) {
            (Dialect::OpenAi, "after")
            | (Dialect::Claude, "after_id")
            | (Dialect::Gemini, "pageToken" | "page_token") => {
                window.after = Some(value.into_owned()).filter(|cursor| !cursor.is_empty());
            }
            (Dialect::OpenAi | Dialect::Claude, "limit")
            | (Dialect::Gemini, "pageSize" | "page_size") => {
                let limit = value
                    .parse()
                    .map_err(|_| error(&name, "expected a page size"))?;
                window.limit = Some(limit).filter(|limit| *limit > 0);
            }
            (Dialect::Claude, "before_id") => {
                return Err(error("before_id", "the target only pages forward"));
            }
            (Dialect::OpenAi, "order") => {
                report.loss("order", "the target has a fixed order");
            }
            (Dialect::Claude, "lifecycle[]" | "lifecycle") => {
                report.loss("lifecycle", "the target does not report a lifecycle");
            }
            // Authentication and the response format are not part of the mapping.
            (Dialect::Gemini, "key" | "alt" | "$alt") => {}
            _ => report.unknown(&name),
        }
    }
    Ok(window)
}

fn directory(target: Dialect) -> &'static str {
    match target {
        Dialect::Gemini => "/v1beta/models",
        _ => "/v1/models",
    }
}

fn fetch(target: Operation, path: String) -> Request {
    let empty = Body::Complete(Default::default());
    versioned(request(Method::GET, path, empty), target)
}

pub(super) fn list(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let (client, upstream) = (source.dialect(), target.dialect());
    let query = request.query.unwrap_or_default();
    let window = window(client, &query, &turn.applied)?;
    let limit = match (upstream, window.limit) {
        (Dialect::OpenAi, limit) => limit,
        (_, Some(limit)) => Some(limit.min(PAGE)),
        // OpenAI returns everything unless asked otherwise.
        (_, None) => (client == Dialect::OpenAi).then_some(PAGE),
    };
    let (after_key, limit_key) = match upstream {
        Dialect::Claude => ("after_id", "limit"),
        Dialect::Gemini => ("pageToken", "pageSize"),
        _ => ("after", "limit"),
    };
    let mut pairs = form_urlencoded::Serializer::new(String::new());
    if let Some(after) = &window.after {
        pairs.append_pair(after_key, after);
    }
    if let Some(limit) = limit {
        pairs.append_pair(limit_key, &limit.to_string());
    }
    let mut native = fetch(target, directory(upstream).into());
    native.query = Some(pairs.finish()).filter(|query| !query.is_empty());

    let reply = Reply::new(source, move |response| async move {
        let report = &turn.applied;
        let response = collect(response, turn.limit).await?;
        let listing = match upstream {
            Dialect::Claude => decode::claude_list(parse(&response.body)?, report),
            Dialect::Gemini => decode::gemini_list(parse(&response.body)?, report),
            _ => decode::openai_list(parse(&response.body)?, &window, report)?,
        };
        match client {
            Dialect::Claude => json_response(response, &encode::claude_list(listing, report)),
            Dialect::Gemini => json_response(response, &encode::gemini_list(listing, report)),
            _ => {
                let paged = window.after.is_some() || window.limit.is_some();
                json_response(response, &encode::openai_list(listing, paged, report))
            }
        }
    });
    Ok((native, reply))
}

pub(super) fn get(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let (client, upstream) = (source.dialect(), target.dialect());
    let requested = requested(&request.path)?;
    let native = turn.model.as_deref().map_or(&*requested, bare).to_owned();
    // A route can rename the model. An alias of the upstream is resolved as usual.
    let renamed = Some(
        turn.client_model
            .as_deref()
            .map_or(&*requested, bare)
            .to_owned(),
    )
    .filter(|name| *name != native);
    let path = format!("{}/{}", directory(upstream), segment(&native));
    let reply = Reply::new(source, move |response| async move {
        let report = &turn.applied;
        let response = collect(response, turn.limit).await?;
        let mut model = match upstream {
            Dialect::Claude => decode::claude(parse(&response.body)?, report),
            Dialect::Gemini => decode::gemini(parse(&response.body)?, report),
            _ => decode::openai(parse(&response.body)?, report)?,
        };
        if let Some(name) = renamed {
            model.id = name;
        }
        match client {
            Dialect::Claude => json_response(response, &encode::claude(model, report)),
            Dialect::Gemini => json_response(response, &encode::gemini(model, report)),
            _ => json_response(response, &encode::openai(model, report)),
        }
    });
    Ok((fetch(target, path), reply))
}

/// The ID may contain slashes, so it is everything after the collection.
fn requested(path: &str) -> Result<String> {
    let id = path.split_once("/models/").map_or("", |(_, id)| id);
    let id = percent_encoding::percent_decode_str(id)
        .decode_utf8()
        .map_err(|_| error("model", "the model ID is not UTF-8"))?;
    if id.is_empty() {
        return Err(error("model", "missing model ID"));
    }
    Ok(id.into_owned())
}
