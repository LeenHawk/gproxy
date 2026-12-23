//! Only host-projected metadata and the current decoded unit are visible to predicates.
use crate::{Direction, Edit, edit::lookup, state::State};
use gpmux_expression::{Kind, Scalar, Value};
use http::HeaderMap;
use std::collections::BTreeMap;

/// Metadata for the selected upstream operation, before request edits.
/// Supply only rule-visible headers, never channel credentials or signing material.
#[derive(Clone, Copy, Default)]
pub struct Facts<'a> {
    pub model: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub dialect: Option<&'a str>,
    pub streaming: Option<bool>,
    pub user: Option<&'a str>,
    pub user_groups: &'a [&'a str],
    pub model_groups: &'a [&'a str],
    pub provider_groups: &'a [&'a str],
    pub upstream_groups: &'a [&'a str],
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
    UserGroup(&'a str),
    ModelGroup(&'a str),
    ProviderGroup(&'a str),
    UpstreamGroup(&'a str),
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
        let prefixes: [(&str, WithKey<'a>); 12] = [
            ("caller.groups.", Self::UserGroup),
            ("model.groups.", Self::ModelGroup),
            ("provider.groups.", Self::ProviderGroup),
            ("upstream.groups.", Self::UpstreamGroup),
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
            | Self::Organization
            | Self::Provider
            | Self::Channel
            | Self::CredentialId
            | Self::RequestHeader(_)
            | Self::ResponseHeader(_) => Kind::Text,
            Self::UserGroup(_)
            | Self::ModelGroup(_)
            | Self::ProviderGroup(_)
            | Self::UpstreamGroup(_)
            | Self::Streaming
            | Self::RequestChanged
            | Self::CredentialTag(_)
            | Self::Changed(_) => Kind::Bool,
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
        self.when.as_ref().is_none_or(|when| {
            when.test(|name| self.read(name, body, event, facts, changed, state))
        })
    }

    /// Judge from the metadata alone, before paying for a decoded body.
    pub(super) fn may_match(&self, facts: &Facts<'_>, changed: bool, state: &State) -> bool {
        self.when.as_ref().is_none_or(|when| {
            when.may_match(
                |name| Field::parse(name).is_some_and(|field| field.known(self.direction)),
                |name| self.read(name, None, None, facts, changed, state),
            )
        })
    }

    pub(super) fn retain(
        &self,
        facts: &Facts<'_>,
        changed: bool,
        state: &State,
        known: &mut BTreeMap<String, Value>,
    ) {
        let Some(when) = &self.when else { return };
        // Already validated at compile time. This only visits the fields.
        let _ = when.validate(Kind::Bool, |name| {
            let field = Field::parse(name)?;
            if field.known(self.direction)
                && let Some(value) = self.read(name, None, None, facts, changed, state)
            {
                let value = match value {
                    Scalar::Text(text) => text.into(),
                    Scalar::Number(number) => Value::Number(number),
                    Scalar::Bool(flag) => flag.into(),
                    Scalar::Null => Value::Null,
                };
                known.insert(name.to_owned(), value);
            }
            Some(field.kind())
        });
    }

    fn read<'a>(
        &self,
        name: &str,
        body: Option<&'a Value>,
        event: Option<&'a str>,
        facts: &Facts<'a>,
        changed: bool,
        state: &'a State,
    ) -> Option<Scalar<'a>> {
        if let Some(value) = state.known.get(name) {
            return Scalar::from_json(value);
        }
        let request = self.direction == Direction::Request;
        let request_body = if request {
            body.or(facts.request_body)
        } else {
            facts.request_body
        };
        match Field::parse(name)? {
            Field::Model => facts.model.map(Scalar::Text),
            Field::Operation => facts.operation.map(Scalar::Text),
            Field::Dialect => facts.dialect.map(Scalar::Text),
            Field::Streaming => facts.streaming.map(Scalar::Bool),
            Field::RequestChanged => Some(Scalar::Bool(changed)),
            Field::Status => facts.status.map(|v| Scalar::Number(v.into())),
            Field::EventType => event.map(Scalar::Text),
            Field::User => facts.user.map(Scalar::Text),
            Field::UserGroup(g) => Some(Scalar::Bool(facts.user_groups.contains(&g))),
            Field::ModelGroup(g) => Some(Scalar::Bool(facts.model_groups.contains(&g))),
            Field::ProviderGroup(g) => Some(Scalar::Bool(facts.provider_groups.contains(&g))),
            Field::UpstreamGroup(g) => Some(Scalar::Bool(facts.upstream_groups.contains(&g))),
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
        }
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
