//! Interactions that ran on another protocol. The gateway keeps the finished
//! resource with its whole input, so a later turn needs no other record.
use super::{
    exchange, new_id,
    records::{self, Records},
};
use crate::{
    Error, Resource, Route, StateError,
    api::invalid,
    convert::codec,
    engine::{Target, metering::Format, upstream},
    protocol::OperationKind,
    transport::{Body, Request, Response},
};
use bytes::Bytes;
use http::{
    HeaderMap, StatusCode,
    header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

mod stream;
pub(super) use stream::Steps;

const KIND: &str = "interaction";
const PREFIX: &str = "interaction_gw_";

type Fields = Map<String, Value>;

pub(super) fn issue() -> String {
    format!("{PREFIX}{}", new_id())
}

pub(super) fn issued(id: &str) -> bool {
    id.starts_with(PREFIX)
}

use super::history::Issuer;

#[derive(Serialize, Deserialize)]
struct Record {
    model: Option<String>,
    issuer: Issuer,
    input: Vec<Value>,
    /// The resource as a client retrieves it, including its steps.
    interaction: Value,
}

/// What an expanded request may only send to the issuer of its history.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Continuation(Option<Past>);

#[derive(Clone, Serialize, Deserialize)]
struct Past {
    id: String,
    issuer: Issuer,
    /// Number of input steps that came from the history.
    steps: usize,
    signatures: Vec<(usize, String)>,
    token: bool,
}

/// Replace a gateway ID with the steps it stands for. Their signatures stay
/// out of the request until [`Continuation::restore`] knows the target.
pub(super) async fn expand(
    records: &Records,
    request: &mut Request,
    route: &mut Route,
) -> Result<Continuation, Error> {
    #[derive(Deserialize)]
    struct Head {
        previous_interaction_id: Option<String>,
    }
    if route.operation.kind() != OperationKind::CreateInteraction {
        return Ok(Continuation::default());
    }
    let head: Head = serde_json::from_slice(complete(&request.body)?)
        .map_err(|_| invalid("body", "invalid interaction metadata"))?;
    let Some(id) = head.previous_interaction_id.filter(|id| issued(id)) else {
        return Ok(Continuation::default());
    };
    let (record, _) = records
        .get::<Record>(KIND, &id)
        .await?
        .filter(|(record, _)| finished(&record.interaction))
        .ok_or(Error::State(StateError::Missing))?;
    let mut body = fields(request)?;
    body.remove("previous_interaction_id");
    if !given(&body, "model") && !given(&body, "agent") {
        let model = record.model.ok_or(Error::Unavailable)?;
        body.insert("model".into(), model.as_str().into());
        route.model = Some(model);
    }
    let token = given(&body, "continuation_token");

    let mut input = record.input;
    let mut interaction = record.interaction;
    if let Value::Array(steps) = interaction["steps"].take() {
        input.extend(steps);
    }
    let mut signatures = Vec::new();
    for (index, step) in input.iter_mut().enumerate() {
        if let Some(Value::String(signature)) =
            step.as_object_mut().and_then(|s| s.remove("signature"))
        {
            signatures.push((index, signature));
        }
    }
    let steps = input.len();
    let added = body.remove("input").filter(|input| !input.is_null());
    input.extend(as_steps(added.ok_or_else(|| {
        invalid("input", "expected the input of this turn")
    })?));
    body.insert("input".into(), input.into());
    write(request, &body)?;
    if complete(&request.body)?.len() > records.limit {
        return Err(Error::Limit);
    }
    route
        .resources
        .retain(|resource| !matches!(resource, Resource::Interaction(known) if *known == id));
    Ok(Continuation(Some(Past {
        id,
        issuer: record.issuer,
        steps,
        signatures,
        token,
    })))
}

impl Continuation {
    /// A token can only be used by the operation that produced it. Plain
    /// history can move, with signatures removed by restore.
    pub fn accepts(&self, target: &Target, operation: crate::protocol::Operation) -> bool {
        self.0
            .as_ref()
            .is_none_or(|past| !past.token || past.issuer.matches(target, operation))
    }

    pub fn verify(&self, planned: &Target, dispatched: &Target) -> Result<(), Error> {
        if let Some(past) = &self.0
            && (past.token || !past.signatures.is_empty())
            && past.issuer.matches(planned, planned.operation)
        {
            past.issuer.verify(dispatched)?;
        }
        Ok(())
    }

    pub fn previous(&self) -> Option<&str> {
        self.0.as_ref().map(|past| past.id.as_str())
    }

    /// Call for every selected target, native ones too, with its own copy of
    /// the expanded request.
    pub fn restore(&self, target: &Target, request: &mut Request) -> Result<(), Error> {
        let Some(past) = &self.0 else {
            return Ok(());
        };
        let own = past.issuer.matches(target, target.operation);
        if past.token && !own {
            return Err(invalid(
                "continuation_token",
                "only the upstream that issued the token can continue it",
            ));
        }
        let native = target.operation.kind() == OperationKind::CreateInteraction;
        if !native && (!own || past.signatures.is_empty()) {
            return Ok(());
        }
        let mut body = fields(request)?;
        let input = body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .ok_or(Error::Unavailable)?;
        if own {
            for (index, signature) in &past.signatures {
                let step = input.get_mut(*index).and_then(Value::as_object_mut);
                step.ok_or(Error::Unavailable)?
                    .insert("signature".into(), signature.as_str().into());
            }
        }
        if native {
            let mut index = 0;
            // A native upstream rejects thoughts that it cannot verify.
            input.retain(|step| {
                let old = index < past.steps;
                index += 1;
                !old || step["type"] != "thought" || step.get("signature").is_some()
            });
        }
        write(request, &body)
    }
}

/// One converted interaction that has not finished yet.
pub(super) struct Turn {
    records: Records,
    id: String,
    /// The client already has the ID, so it can also look up a failure.
    reserved: bool,
    store: bool,
    model: Option<String>,
    input: Vec<Value>,
    /// Shown to the client, see [`Continuation::previous`].
    pub previous: Option<String>,
}

pub(super) fn prepare(
    records: Records,
    request: &mut Request,
    id: Option<String>,
) -> Result<Turn, Error> {
    let mut body = fields(request)?;
    let store = flag(&body, "store")?.unwrap_or(true);
    let background = flag(&body, "background")?.unwrap_or(false);
    if background && !store {
        return Err(invalid("store", "a background interaction must be stored"));
    }
    body.remove("background");
    // An explicit refusal also applies to an upstream that stores by default.
    if store {
        body.remove("store");
    }
    let input = match body.get("input") {
        Some(input) if store => as_steps(input.clone()),
        _ => Vec::new(),
    };
    let model = body.get("model").and_then(Value::as_str).map(str::to_owned);
    write(request, &body)?;
    Ok(Turn {
        records,
        reserved: id.is_some(),
        id: id.unwrap_or_else(issue),
        store,
        model,
        input,
        previous: None,
    })
}

impl Turn {
    /// The turn is stored before the client learns that it has finished. One
    /// that fails or breaks off can never be continued.
    pub async fn watch(
        mut self,
        planned: &Target,
        target: &Target,
        mut response: Response,
    ) -> Result<Response, Error> {
        if !response.status.is_success() {
            return Ok(response);
        }
        let mut issuer = Issuer::of(planned);
        issuer.dispatched(target);
        response.headers.remove(CONTENT_LENGTH);
        if upstream::format(&response.headers) == Format::Sse {
            let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
            let frames = codec::Records::new(body, self.records.limit);
            response.body = stream::watch(self, issuer, frames);
            return Ok(response);
        }
        exchange::collect(&mut response, self.records.limit).await?;
        let mut interaction: Value = serde_json::from_slice(complete(&response.body)?)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| crate::api::invalid_response("response", "not an interaction"))?;
        self.identify(&mut interaction);
        let bytes = encode(&interaction)?;
        self.commit(issuer, interaction).await?;
        response.body = Body::Complete(bytes);
        Ok(response)
    }

    pub(super) fn identify(&self, interaction: &mut Value) {
        interaction["id"] = self.id.as_str().into();
        if let Some(previous) = &self.previous {
            interaction["previous_interaction_id"] = previous.as_str().into();
        }
    }

    async fn commit(&mut self, issuer: Issuer, interaction: Value) -> Result<(), Error> {
        if !self.store || !(self.reserved || finished(&interaction)) {
            return Ok(());
        }
        let record = Record {
            model: self.model.take(),
            issuer,
            input: std::mem::take(&mut self.input),
            interaction,
        };
        self.records.put(KIND, &self.id, None, &record).await?;
        Ok(())
    }
}

pub(super) async fn document(records: &Records, id: &str) -> Result<Value, Error> {
    Ok(load(records, id).await?.0.interaction)
}

pub(super) async fn retrieve(
    records: &Records,
    id: &str,
    request: Request,
) -> Result<Response, Error> {
    let (record, _) = load(records, id).await?;
    let (mut streaming, mut last) = (false, None);
    let query = request.query.unwrap_or_default();
    for (name, value) in form_urlencoded::parse(query.as_bytes()) {
        match name.as_ref() {
            "stream" => {
                streaming = value
                    .parse()
                    .map_err(|_| invalid("stream", "expected true or false"))?;
            }
            "last_event_id" => last = Some(value.into_owned()),
            _ => {}
        }
    }
    if !streaming {
        if last.is_some() {
            return Err(invalid("last_event_id", "only a stream can be resumed"));
        }
        return records::json(StatusCode::OK, &record.interaction);
    }
    let body = stream::replay(record.interaction, last.as_deref())?;
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    Ok(Response {
        status: StatusCode::OK,
        headers,
        body: Body::Complete(body),
    })
}

pub(super) async fn delete(records: &Records, id: &str) -> Result<Response, Error> {
    let (_, stamp) = load(records, id).await?;
    records.remove(KIND, id, &stamp).await?;
    records::json(StatusCode::OK, &json!({}))
}

async fn load(records: &Records, id: &str) -> Result<(Record, records::Stamp), Error> {
    let found = match issued(id) {
        true => records.get(KIND, id).await?,
        false => None,
    };
    found.ok_or(Error::Resource(crate::resource::Error::NotFound))
}

/// Whether a later turn can continue from the interaction.
fn finished(interaction: &Value) -> bool {
    matches!(
        interaction["status"].as_str(),
        Some("completed" | "incomplete" | "requires_action" | "requires_continuation")
    )
}

/// The input as steps, which is the only form that can follow a history.
fn as_steps(input: Value) -> Vec<Value> {
    let values = match input {
        Value::String(text) => vec![json!({ "type": "text", "text": text })],
        Value::Array(values) => values,
        value => vec![value],
    };
    let mut steps = Vec::new();
    let mut content = Vec::new();
    let user = |content: &mut Vec<Value>, steps: &mut Vec<Value>| {
        if !content.is_empty() {
            let content = std::mem::take(content);
            steps.push(json!({ "type": "user_input", "content": content }));
        }
    };
    for value in values {
        if matches!(
            value["type"].as_str(),
            Some("text" | "image" | "audio" | "video" | "document")
        ) {
            content.push(value);
        } else {
            user(&mut content, &mut steps);
            steps.push(value);
        }
    }
    user(&mut content, &mut steps);
    steps
}

fn given(body: &Fields, name: &str) -> bool {
    body.get(name).is_some_and(|value| !value.is_null())
}

fn flag(body: &Fields, name: &str) -> Result<Option<bool>, Error> {
    match body.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid(name, "expected a boolean")),
    }
}

fn complete(body: &Body) -> Result<&Bytes, Error> {
    match body {
        Body::Complete(bytes) => Ok(bytes),
        Body::Stream(_) => Err(invalid("body", "expected a complete JSON body")),
    }
}

fn fields(request: &Request) -> Result<Fields, Error> {
    serde_json::from_slice(complete(&request.body)?)
        .map_err(|_| invalid("body", "expected a JSON object"))
}

fn write(request: &mut Request, body: &Fields) -> Result<(), Error> {
    request.body = Body::Complete(encode(body)?);
    request.headers.remove(CONTENT_LENGTH);
    Ok(())
}

fn encode(value: &impl Serialize) -> Result<Bytes, Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Unavailable)?;
    Ok(bytes.into())
}
