//! Only host-projected metadata and the current decoded unit are visible to predicates.
use crate::{Direction, Edit, Stage, Unit};
use gpmux_expression::{Kind, Value};
use http::HeaderMap;

/// Supply the same original request facts on each call. Only pass headers approved for rules.
#[derive(Default)]
pub struct Facts<'a> {
    pub model: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub dialect: Option<&'a str>,
    pub streaming: Option<bool>,
    pub user: Option<&'a str>,
    pub team: Option<&'a str>,
    pub organization: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub channel: Option<&'a str>,
    pub credential_id: Option<&'a str>,
    pub credential_tags: &'a [&'a str],
    pub status: Option<u16>,
    pub request_headers: Option<&'a HeaderMap>,
    pub response_headers: Option<&'a HeaderMap>,
    pub request_body: Option<&'a Value>,
    pub response_body: Option<&'a Value>,
}

impl Edit {
    pub(super) fn validate_when(
        &self,
        direction: Direction,
        paired: bool,
    ) -> Result<(), &'static str> {
        let Some(when) = &self.when else {
            return Ok(());
        };
        let response = direction == Direction::Response;
        let selected = response || self.stage != Stage::Client;
        when.validate(Kind::Bool, |field| match field {
            "request.model"
            | "request.operation"
            | "request.dialect"
            | "caller.user"
            | "caller.team"
            | "caller.organization"
            | "event.type" => Some(Kind::Text),
            "request.streaming" => Some(Kind::Bool),
            "provider.id" | "provider.channel" | "credential.id" if selected => Some(Kind::Text),
            _ if selected && field.starts_with("credential.tags.") => Some(Kind::Bool),
            "request.changed" if response => Some(Kind::Bool),
            "response.status" if response => Some(Kind::Number),
            "state.original" if response && paired => Some(Kind::Dynamic),
            _ if field.starts_with("request.body.")
                || (response && field.starts_with("response.body.")) =>
            {
                Some(Kind::Dynamic)
            }
            _ if field.starts_with("request.headers.")
                || (response && field.starts_with("response.headers.")) =>
            {
                Some(Kind::Text)
            }
            _ => None,
        })
    }

    pub(super) fn matches(
        &self,
        direction: Direction,
        unit: &Unit<'_>,
        facts: &Facts<'_>,
        changed: bool,
        original: Option<&Value>,
    ) -> bool {
        let Some(when) = &self.when else { return true };
        let (body, event) = match unit {
            Unit::Json { value, event } => (Some(&**value), *event),
            _ => (None, None),
        };
        let request = direction == Direction::Request;
        let request_body = if request {
            body.or(facts.request_body)
        } else {
            facts.request_body
        };
        when.test(|field| match field {
            "request.model" => facts.model.map(Value::from),
            "request.operation" => facts.operation.map(Value::from),
            "request.dialect" => facts.dialect.map(Value::from),
            "request.streaming" => facts.streaming.map(Value::from),
            "request.changed" => Some(changed.into()),
            "response.status" => facts.status.map(Value::from),
            "event.type" => event.map(Value::from),
            "state.original" => original
                .filter(|v| !v.is_array() && !v.is_object())
                .cloned(),
            "caller.user" => facts.user.map(Value::from),
            "caller.team" => facts.team.map(Value::from),
            "caller.organization" => facts.organization.map(Value::from),
            "provider.id" => facts.provider.map(Value::from),
            "provider.channel" => facts.channel.map(Value::from),
            "credential.id" => facts.credential_id.map(Value::from),
            _ => {
                if let Some(tag) = field.strip_prefix("credential.tags.") {
                    return facts
                        .credential_id
                        .map(|_| facts.credential_tags.contains(&tag).into());
                }
                if let Some(path) = field.strip_prefix("request.body.") {
                    return scalar(request_body?, path);
                }
                if let Some(path) = field.strip_prefix("response.body.") {
                    return scalar(body.or(facts.response_body)?, path);
                }
                let (headers, name) = if let Some(name) = field.strip_prefix("request.headers.") {
                    (facts.request_headers?, name)
                } else {
                    (
                        facts.response_headers?,
                        field.strip_prefix("response.headers.")?,
                    )
                };
                let value = headers.get(name.replace('_', "-"))?;
                if value.is_sensitive() {
                    return None;
                }
                Some(value.to_str().ok()?.into())
            }
        })
    }
}

fn scalar(mut v: &Value, path: &str) -> Option<Value> {
    for key in path.split('.') {
        v = match v {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            Value::Object(map) => map.get(key)?,
            _ => return None,
        };
    }
    (!v.is_object() && !v.is_array()).then(|| v.clone())
}
