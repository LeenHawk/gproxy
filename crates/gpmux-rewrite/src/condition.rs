//! Only host-projected metadata and the current decoded unit are visible to predicates.
use crate::{Direction, edit::lookup, state::State};
use gpmux_expression::{Expression, Kind, Program, Scalar, Value};
use http::{HeaderMap, HeaderName};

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

pub(super) enum Field {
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
    CredentialTag(String),
    Changed(String),
    Original(String),
    Variable(String),
    RequestBody(Vec<String>),
    ResponseBody(Vec<String>),
    RequestHeader(HeaderName),
    ResponseHeader(HeaderName),
}

impl Field {
    fn parse(name: &str) -> Option<Self> {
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
            _ => return Self::with_key(name),
        })
    }

    fn with_key(name: &str) -> Option<Self> {
        let key = |prefix| name.strip_prefix(prefix);
        let path = |keys: &str| keys.split('.').map(str::to_owned).collect();
        let header = |name: &str| HeaderName::from_bytes(name.replace('_', "-").as_bytes()).ok();
        Some(if let Some(tag) = key("credential.tags.") {
            Self::CredentialTag(tag.into())
        } else if let Some(rule) = key("changed.") {
            Self::Changed(rule.into())
        } else if let Some(rule) = key("original.") {
            Self::Original(rule.into())
        } else if let Some(rule) = key("vars.") {
            Self::Variable(rule.into())
        } else if let Some(keys) = key("request.body.") {
            Self::RequestBody(path(keys))
        } else if let Some(keys) = key("response.body.") {
            Self::ResponseBody(path(keys))
        } else if let Some(name) = key("request.headers.") {
            Self::RequestHeader(header(name)?)
        } else {
            Self::ResponseHeader(header(key("response.headers.")?)?)
        })
    }

    /// Whether the value is settled before a body of this direction is decoded.
    /// Earlier edits in the same pass can still add records.
    fn known(&self, direction: Direction) -> bool {
        match self {
            Self::EventType | Self::Changed(_) | Self::Original(_) | Self::Variable(_) => false,
            Self::RequestBody(_) => direction == Direction::Response,
            Self::ResponseBody(_) => direction == Direction::Request,
            _ => true,
        }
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

pub(super) fn compile(
    when: Expression,
    direction: Direction,
) -> Result<Program<Field>, &'static str> {
    let field = |name: &str| {
        Field::parse(name)
            .filter(|field| direction == Direction::Response || !field.response_only())
    };
    when.validate(Kind::Bool, |name| field(name).map(|field| field.kind()))?;
    when.compile(field)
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
        self.when.as_ref().is_none_or(|when| {
            when.test(|field| field.read(self.direction, body, event, facts, changed, state))
        })
    }

    /// Judge from the metadata alone, before paying for a decoded body.
    pub(super) fn may_match(&self, facts: &Facts<'_>, changed: bool, state: &State) -> bool {
        self.when.as_ref().is_none_or(|when| {
            when.may_match(
                |field| field.known(self.direction),
                |field| field.read(self.direction, None, None, facts, changed, state),
            )
        })
    }
}

impl Field {
    fn read<'a>(
        &'a self,
        direction: Direction,
        body: Option<&'a Value>,
        event: Option<&'a str>,
        facts: &Facts<'a>,
        changed: bool,
        state: &'a State,
    ) -> Option<Scalar<'a>> {
        match self {
            Self::Model => facts.model.map(Scalar::Text),
            Self::Operation => facts.operation.map(Scalar::Text),
            Self::Dialect => facts.dialect.map(Scalar::Text),
            Self::Streaming => facts.streaming.map(Scalar::Bool),
            Self::RequestChanged => Some(Scalar::Bool(changed)),
            Self::Status => facts.status.map(|v| Scalar::Number(v.into())),
            Self::EventType => event.map(Scalar::Text),
            Self::User => facts.user.map(Scalar::Text),
            Self::Team => facts.team.map(Scalar::Text),
            Self::Organization => facts.organization.map(Scalar::Text),
            Self::Provider => facts.provider.map(Scalar::Text),
            Self::Channel => facts.channel.map(Scalar::Text),
            Self::CredentialId => facts.credential_id.map(Scalar::Text),
            Self::CredentialTag(tag) => facts
                .credential_id
                .map(|_| Scalar::Bool(facts.credential_tags.contains(&tag.as_str()))),
            Self::Changed(key) => Some(Scalar::Bool(state.changed(key))),
            Self::Original(key) => Scalar::from_json(state.original(key)?),
            Self::Variable(key) => Scalar::from_json(state.variable(key)?),
            Self::RequestBody(path) => {
                let body = body.filter(|_| direction == Direction::Request);
                body_field(body.or(facts.request_body)?, path)
            }
            Self::ResponseBody(path) => body_field(body.or(facts.response_body)?, path),
            Self::RequestHeader(name) => header_field(facts.request_headers?, name),
            Self::ResponseHeader(name) => header_field(facts.response_headers?, name),
        }
    }
}

fn body_field<'a>(body: &'a Value, path: &[String]) -> Option<Scalar<'a>> {
    Scalar::from_json(lookup(body, path.iter().map(String::as_str))?)
}

fn header_field<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<Scalar<'a>> {
    let value = headers.get(name)?;
    if value.is_sensitive() {
        return None;
    }
    value.to_str().ok().map(Scalar::Text)
}
