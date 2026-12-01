//! Model listing and lookup across dialects. The full gateway answers these
//! from its model catalogue; this engine has none, so it reads the upstream's
//! own directory and renders each entry in the client's dialect with the
//! defaults the gateway gives a catalogued model that carries no facts (owner
//! = provider name, `created` = 0). The conversion layer refuses to invent
//! those facts, which left every cross-dialect listing here failing.

use gproxy_protocol::{
    Dialect, HttpBody, Operation, OperationKey, WireRequest, WireResponse, codec::read_http_body,
};
use http::{HeaderMap, Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::{
    engine::{CODEC, Refusal, json_response},
    exec::Bound,
};

/// Directory pages followed before giving up on a paginating upstream.
const MAX_PAGES: usize = 20;

pub(crate) async fn answer(
    bound: &Bound,
    client: OperationKey,
    target: Dialect,
    model: Option<&str>,
    path: &str,
    query: Option<&str>,
    headers: &HeaderMap,
) -> Result<WireResponse<HttpBody>, Refusal> {
    let provider = bound.inner.providers[bound.provider].name.as_str();
    if client.operation == Operation::GetModel {
        let id = match model {
            Some(model) => model.to_owned(),
            None => requested_id(path)?,
        };
        let operation = OperationKey {
            operation: Operation::GetModel,
            dialect: target,
        };
        let path = gproxy_convert::get_model_path(target, id.trim_start_matches("models/"))?;
        let entry = fetch(bound, operation, path, None, headers).await?;
        let rendered = render(target, &entry, client.dialect, provider)
            .ok_or_else(|| Refusal::new(StatusCode::BAD_GATEWAY, "the upstream model has no id"))?;
        return Ok(json_response(StatusCode::OK, &rendered));
    }
    if query.is_some_and(|query| !query.is_empty()) {
        return Err(Refusal::new(
            StatusCode::NOT_IMPLEMENTED,
            "client pagination is not converted; the complete directory is returned",
        ));
    }
    let operation = OperationKey {
        operation: Operation::ListModels,
        dialect: target,
    };
    let directory = gproxy_convert::list_models_path(target)?;
    let list = if target == Dialect::Gemini {
        "models"
    } else {
        "data"
    };
    let mut models = Vec::new();
    let mut next = None;
    for _ in 0..MAX_PAGES {
        let page = fetch(bound, operation, directory.to_owned(), next.take(), headers).await?;
        if let Some(entries) = page.get(list).and_then(Value::as_array) {
            models.extend(
                entries
                    .iter()
                    .filter_map(|entry| render(target, entry, client.dialect, provider)),
            );
        }
        next = next_page(target, &page);
        if next.is_none() {
            break;
        }
    }
    let body = match client.dialect {
        Dialect::Gemini => json!({ "models": models }),
        Dialect::Claude => json!({
            "first_id": models.first().and_then(|model| model.get("id")),
            "last_id": models.last().and_then(|model| model.get("id")),
            "has_more": false,
            "data": models,
        }),
        _ => json!({ "object": "list", "data": models }),
    };
    Ok(json_response(StatusCode::OK, &body))
}

async fn fetch(
    bound: &Bound,
    operation: OperationKey,
    path: String,
    query: Option<String>,
    headers: &HeaderMap,
) -> Result<Value, Refusal> {
    let wire = WireRequest {
        method: Method::GET,
        path,
        query,
        headers: headers.clone(),
        body: HttpBody::Bytes(Default::default()),
    };
    let response = bound.native(operation, wire).await?;
    let status = response.status;
    let bytes = read_http_body(response.body, CODEC)
        .await
        .map_err(|error| Refusal::new(StatusCode::BAD_GATEWAY, error.to_string()))?;
    if !status.is_success() {
        let detail = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|body| {
                body.pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
        return Err(Refusal::new(status, detail));
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        Refusal::new(
            StatusCode::BAD_GATEWAY,
            "the upstream model directory is not JSON",
        )
    })
}

/// The query for the next directory page, if the upstream says there is one.
fn next_page(target: Dialect, page: &Value) -> Option<String> {
    match target {
        Dialect::Gemini => page
            .get("nextPageToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(|token| format!("pageSize=1000&pageToken={}", encode(token))),
        Dialect::Claude if page.get("has_more") == Some(&Value::Bool(true)) => page
            .get("last_id")
            .and_then(Value::as_str)
            .map(|last| format!("limit=1000&after_id={}", encode(last))),
        _ => None,
    }
}

fn encode(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn requested_id(path: &str) -> Result<String, Refusal> {
    path.split_once("/models/")
        .map(|(_, tail)| tail)
        .filter(|tail| !tail.is_empty())
        .and_then(|tail| {
            percent_encoding::percent_decode_str(tail)
                .decode_utf8()
                .ok()
        })
        .map(|id| id.into_owned())
        .ok_or_else(|| Refusal::bad_request("expected a `/models/{id}` path"))
}

/// One upstream entry in the client's dialect, as the gateway renders a
/// catalogued model.
fn render(source: Dialect, entry: &Value, client: Dialect, provider: &str) -> Option<Value> {
    let field = if source == Dialect::Gemini {
        "name"
    } else {
        "id"
    };
    let id = entry.get(field).and_then(Value::as_str)?;
    let id = id.strip_prefix("models/").unwrap_or(id);
    let mut value = gproxy_convert::local_model_metadata(&facts(entry), client, provider);
    let object = value.as_object_mut()?;
    match client {
        Dialect::Gemini => {
            object.insert("name".into(), json!(format!("models/{id}")));
        }
        Dialect::Claude => {
            object.insert("id".into(), json!(id));
            object.insert("type".into(), json!("model"));
            object.entry("display_name").or_insert_with(|| json!(id));
            object
                .entry("created_at")
                .or_insert_with(|| json!("1970-01-01T00:00:00Z"));
        }
        _ => {
            object.insert("id".into(), json!(id));
            object.insert("object".into(), json!("model"));
            object.entry("created").or_insert(json!(0));
            object.entry("owned_by").or_insert_with(|| json!(provider));
        }
    }
    Some(value)
}

/// The catalogue facts an upstream entry states, under the gateway's
/// metadata names.
fn facts(entry: &Value) -> Value {
    let mut facts = Map::new();
    for (key, aliases) in [
        ("display_name", &["display_name", "displayName"][..]),
        ("description", &["description"][..]),
        (
            "context_window",
            &[
                "context_window",
                "context_length",
                "max_input_tokens",
                "inputTokenLimit",
            ][..],
        ),
        (
            "max_output_tokens",
            &["max_output_tokens", "max_tokens", "outputTokenLimit"][..],
        ),
        (
            "thinking_supported",
            &["thinking_supported", "thinking"][..],
        ),
        ("version", &["version"][..]),
        ("base_model_id", &["baseModelId", "base_model_id"][..]),
        (
            "generation_methods",
            &["generation_methods", "supportedGenerationMethods"][..],
        ),
        ("created", &["created"][..]),
        ("owned_by", &["owned_by"][..]),
        ("created_at", &["created_at"][..]),
    ] {
        if let Some(value) = aliases
            .iter()
            .find_map(|alias| entry.get(alias))
            .filter(|value| !value.is_null())
        {
            facts.insert(key.into(), value.clone());
        }
    }
    Value::Object(facts)
}
