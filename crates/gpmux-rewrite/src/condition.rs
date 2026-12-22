//! Only host-projected metadata and the current decoded unit are visible to predicates.
use crate::{Direction, Edit, state::State};
use gpmux_expression::{Kind, Scalar, Value};
use http::HeaderMap;

/// Metadata for the selected upstream operation, before request edits.
/// Supply only rule-visible headers, never channel credentials or signing material.
#[derive(Clone, Copy, Default)]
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
    pub(super) fn validate_when(&self, direction: Direction) -> Result<(), &'static str> {
        let Some(when) = &self.when else {
            return Ok(());
        };
        let response = direction == Direction::Response;
        when.validate(Kind::Bool, |field| match field {
            "request.model"
            | "request.operation"
            | "request.dialect"
            | "caller.user"
            | "caller.team"
            | "caller.organization"
            | "event.type" => Some(Kind::Text),
            "request.streaming" => Some(Kind::Bool),
            "provider.id" | "provider.channel" | "credential.id" => Some(Kind::Text),
            _ if field.starts_with("credential.tags.") => Some(Kind::Bool),
            "request.changed" if response => Some(Kind::Bool),
            "response.status" if response => Some(Kind::Number),
            _ if field.starts_with("changed.") => Some(Kind::Bool),
            _ if field.starts_with("original.") || field.starts_with("vars.") => {
                Some(Kind::Dynamic)
            }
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
}

impl crate::edit::Compiled {
    pub(super) fn matches(
        &self,
        body: Option<&Value>,
        event: Option<&str>,
        facts: &Facts<'_>,
        changed: bool,
        state: &State,
    ) -> bool {
        let Some(when) = &self.when else { return true };
        let request = self.direction == Direction::Request;
        let request_body = if request {
            body.or(facts.request_body)
        } else {
            facts.request_body
        };
        when.test(|field| match field {
            "request.model" => facts.model.map(Scalar::Text),
            "request.operation" => facts.operation.map(Scalar::Text),
            "request.dialect" => facts.dialect.map(Scalar::Text),
            "request.streaming" => facts.streaming.map(Scalar::Bool),
            "request.changed" => Some(Scalar::Bool(changed)),
            "response.status" => facts.status.map(|v| Scalar::Number(v.into())),
            "event.type" => event.map(Scalar::Text),
            "caller.user" => facts.user.map(Scalar::Text),
            "caller.team" => facts.team.map(Scalar::Text),
            "caller.organization" => facts.organization.map(Scalar::Text),
            "provider.id" => facts.provider.map(Scalar::Text),
            "provider.channel" => facts.channel.map(Scalar::Text),
            "credential.id" => facts.credential_id.map(Scalar::Text),
            _ => {
                if let Some(key) = field.strip_prefix("changed.") {
                    return Some(Scalar::Bool(state.changed(key)));
                }
                if let Some(key) = field.strip_prefix("original.") {
                    return Scalar::from_json(state.original(key)?);
                }
                if let Some(key) = field.strip_prefix("vars.") {
                    return Scalar::from_json(state.variable(key)?);
                }
                if let Some(tag) = field.strip_prefix("credential.tags.") {
                    return facts
                        .credential_id
                        .map(|_| Scalar::Bool(facts.credential_tags.contains(&tag)));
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
                Some(Scalar::Text(value.to_str().ok()?))
            }
        })
    }
}

fn scalar<'a>(mut v: &'a Value, path: &str) -> Option<Scalar<'a>> {
    for key in path.split('.') {
        v = match v {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            Value::Object(map) => map.get(key)?,
            _ => return None,
        };
    }
    Scalar::from_json(v)
}
