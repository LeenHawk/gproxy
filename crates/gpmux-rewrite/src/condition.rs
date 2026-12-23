//! Only host-projected metadata and the current decoded unit are visible to predicates.
use crate::{Direction, Edit, edit::lookup, state::State};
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

enum Field<'a> {
    Model,
    Operation,
    Dialect,
    Streaming,
    RequestChanged,
    Status,
    EventType,
    User,
    Team,
    Organization,
    Provider,
    Channel,
    CredentialId,
    CredentialTag(&'a str),
    Changed(&'a str),
    Original(&'a str),
    Variable(&'a str),
    RequestBody(&'a str),
    ResponseBody(&'a str),
    RequestHeader(&'a str),
    ResponseHeader(&'a str),
}

type WithKey<'a> = fn(&'a str) -> Field<'a>;

impl<'a> Field<'a> {
    fn parse(name: &'a str) -> Option<Self> {
        let prefixes: [(&str, WithKey<'a>); 8] = [
            ("credential.tags.", Self::CredentialTag),
            ("changed.", Self::Changed),
            ("original.", Self::Original),
            ("vars.", Self::Variable),
            ("request.body.", Self::RequestBody),
            ("response.body.", Self::ResponseBody),
            ("request.headers.", Self::RequestHeader),
            ("response.headers.", Self::ResponseHeader),
        ];
        Some(match name {
            "request.model" => Self::Model,
            "request.operation" => Self::Operation,
            "request.dialect" => Self::Dialect,
            "request.streaming" => Self::Streaming,
            "request.changed" => Self::RequestChanged,
            "response.status" => Self::Status,
            "event.type" => Self::EventType,
            "caller.user" => Self::User,
            "caller.team" => Self::Team,
            "caller.organization" => Self::Organization,
            "provider.id" => Self::Provider,
            "provider.channel" => Self::Channel,
            "credential.id" => Self::CredentialId,
            _ => {
                return prefixes
                    .iter()
                    .find_map(|(prefix, field)| name.strip_prefix(prefix).map(field));
            }
        })
    }

    fn response_only(&self) -> bool {
        matches!(
            self,
            Self::RequestChanged | Self::Status | Self::ResponseBody(_) | Self::ResponseHeader(_)
        )
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Model
            | Self::Operation
            | Self::Dialect
            | Self::EventType
            | Self::User
            | Self::Team
            | Self::Organization
            | Self::Provider
            | Self::Channel
            | Self::CredentialId
            | Self::RequestHeader(_)
            | Self::ResponseHeader(_) => Kind::Text,
            Self::Streaming | Self::RequestChanged | Self::CredentialTag(_) | Self::Changed(_) => {
                Kind::Bool
            }
            Self::Status => Kind::Number,
            Self::Original(_)
            | Self::Variable(_)
            | Self::RequestBody(_)
            | Self::ResponseBody(_) => Kind::Dynamic,
        }
    }
}

impl Edit {
    pub(super) fn validate_when(&self, direction: Direction) -> Result<(), &'static str> {
        let Some(when) = &self.when else {
            return Ok(());
        };
        when.validate(Kind::Bool, |name| {
            Field::parse(name)
                .filter(|field| direction == Direction::Response || !field.response_only())
                .map(|field| field.kind())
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
        when.test(|name| match Field::parse(name)? {
            Field::Model => facts.model.map(Scalar::Text),
            Field::Operation => facts.operation.map(Scalar::Text),
            Field::Dialect => facts.dialect.map(Scalar::Text),
            Field::Streaming => facts.streaming.map(Scalar::Bool),
            Field::RequestChanged => Some(Scalar::Bool(changed)),
            Field::Status => facts.status.map(|v| Scalar::Number(v.into())),
            Field::EventType => event.map(Scalar::Text),
            Field::User => facts.user.map(Scalar::Text),
            Field::Team => facts.team.map(Scalar::Text),
            Field::Organization => facts.organization.map(Scalar::Text),
            Field::Provider => facts.provider.map(Scalar::Text),
            Field::Channel => facts.channel.map(Scalar::Text),
            Field::CredentialId => facts.credential_id.map(Scalar::Text),
            Field::CredentialTag(tag) => facts
                .credential_id
                .map(|_| Scalar::Bool(facts.credential_tags.contains(&tag))),
            Field::Changed(key) => Some(Scalar::Bool(state.changed(key))),
            Field::Original(key) => Scalar::from_json(state.original(key)?),
            Field::Variable(key) => Scalar::from_json(state.variable(key)?),
            Field::RequestBody(path) => body_field(request_body?, path),
            Field::ResponseBody(path) => body_field(body.or(facts.response_body)?, path),
            Field::RequestHeader(name) => header_field(facts.request_headers?, name),
            Field::ResponseHeader(name) => header_field(facts.response_headers?, name),
        })
    }
}

fn body_field<'a>(body: &'a Value, path: &str) -> Option<Scalar<'a>> {
    Scalar::from_json(lookup(body, path.split('.'))?)
}

fn header_field<'a>(headers: &'a HeaderMap, name: &str) -> Option<Scalar<'a>> {
    let value = headers.get(name.replace('_', "-"))?;
    if value.is_sensitive() {
        return None;
    }
    value.to_str().ok().map(Scalar::Text)
}
