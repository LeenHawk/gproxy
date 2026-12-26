//! Only host-projected metadata, the current decoded unit and the few values kept
//! from earlier parts of the exchange are visible to predicates.
use crate::{Direction, Edit, Target, edit::lookup, state::State};
use gpmux_expression::{Kind, Scalar, Value};
use http::{HeaderMap, HeaderName};
use std::collections::BTreeMap;

/// Metadata for the selected upstream operation, before request edits.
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
    pub status: Option<u16>,
}

/// A value that a condition reads after the unit it comes from has passed.
pub(super) struct Read {
    field: String,
    source: Source,
}

enum Source {
    CallerHeader(HeaderName),
    ReplyHeader(HeaderName),
    RequestBody(String),
}

/// One part of the exchange, while it is at hand.
pub(super) enum Seen<'a> {
    Caller(&'a HeaderMap),
    Request(&'a Value),
    Reply(&'a HeaderMap),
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
        let prefixes: [(&str, WithKey<'a>); 11] = [
            ("caller.groups.", Self::UserGroup),
            ("model.groups.", Self::ModelGroup),
            ("provider.groups.", Self::ProviderGroup),
            ("upstream.groups.", Self::UpstreamGroup),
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
    fn known(&self, direction: Direction, replied: bool) -> bool {
        match self {
            Self::EventType
            | Self::Changed(_)
            | Self::Original(_)
            | Self::Variable(_)
            | Self::ResponseBody(_) => false,
            Self::RequestBody(_) => direction == Direction::Response && replied,
            Self::RequestChanged | Self::Status | Self::ResponseHeader(_) => replied,
            _ => true,
        }
    }

    /// Headers and queries are edited apart from any record of the reply.
    fn available(&self, direction: Direction, record: bool) -> bool {
        match self {
            Self::RequestChanged | Self::Status | Self::ResponseHeader(_) => {
                direction == Direction::Response
            }
            Self::ResponseBody(_) => direction == Direction::Response && record,
            Self::EventType => record,
            _ => true,
        }
    }

    /// None if the value is at hand whenever the condition is tested.
    fn source(&self, direction: Direction, record: bool) -> Option<Source> {
        match self {
            Self::RequestHeader(name) => Some(Source::CallerHeader(header_name(name)?)),
            Self::ResponseHeader(name) => Some(Source::ReplyHeader(header_name(name)?)),
            Self::RequestBody(path) if direction == Direction::Response || !record => {
                Some(Source::RequestBody((*path).to_owned()))
            }
            _ => None,
        }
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
    pub(super) fn validate_when(&self, direction: Direction) -> Result<Vec<Read>, &'static str> {
        let mut reads = Vec::new();
        let Some(when) = &self.when else {
            return Ok(reads);
        };
        let record = matches!(self.targets.first(), Some(Target::Json { .. }));
        when.validate(Kind::Bool, |name| {
            let field = Field::parse(name).filter(|field| field.available(direction, record))?;
            if let Some(source) = field.source(direction, record) {
                reads.push(Read {
                    field: name.to_owned(),
                    source,
                });
            }
            Some(field.kind())
        })?;
        Ok(reads)
    }
}

impl crate::edit::Compiled {
    /// Copy what the condition reads from this part, and nothing else of it.
    pub(super) fn keep(&self, seen: &Seen<'_>, known: &mut BTreeMap<String, Value>) {
        for Read { field, source } in &self.reads {
            let value = match (source, seen) {
                (Source::CallerHeader(name), Seen::Caller(headers))
                | (Source::ReplyHeader(name), Seen::Reply(headers)) => header_value(headers, name),
                (Source::RequestBody(path), Seen::Request(body)) => lookup(body, path.split('.'))
                    .filter(|value| !value.is_object() && !value.is_array())
                    .cloned(),
                _ => None,
            };
            if let Some(value) = value {
                known.insert(field.clone(), value);
            }
        }
    }

    /// Whether the condition needs a value of the request body kept for later.
    pub(super) fn reads_request(&self) -> bool {
        self.reads
            .iter()
            .any(|read| matches!(read.source, Source::RequestBody(_)))
    }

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

    /// Judge from what is settled so far, before paying for a decoded body.
    pub(super) fn may_match(&self, facts: &Facts<'_>, changed: bool, state: &State) -> bool {
        self.when.as_ref().is_none_or(|when| {
            when.may_match(
                |name| {
                    Field::parse(name)
                        .is_some_and(|field| field.known(self.direction, state.replied))
                },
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
            if field.known(self.direction, state.replied)
                && state.kept(name).is_none()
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
        let field = Field::parse(name)?;
        // The record being edited wins over what was kept of the same body.
        if let Field::RequestBody(path) = field
            && self.direction == Direction::Request
            && self.is_json()
        {
            return body_field(body?, path);
        }
        if let Some(value) = state.kept(name) {
            return Scalar::from_json(value);
        }
        match field {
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
            Field::Changed(key) => Some(Scalar::Bool(state.changed(key))),
            Field::Original(key) => Scalar::from_json(state.original(key)?),
            Field::Variable(key) => Scalar::from_json(state.variable(key)?),
            Field::ResponseBody(path) => body_field(body?, path),
            Field::RequestBody(_) | Field::RequestHeader(_) | Field::ResponseHeader(_) => None,
        }
    }
}

fn body_field<'a>(body: &'a Value, path: &str) -> Option<Scalar<'a>> {
    Scalar::from_json(lookup(body, path.split('.'))?)
}

fn header_name(field: &str) -> Option<HeaderName> {
    HeaderName::from_bytes(field.replace('_', "-").as_bytes()).ok()
}

fn header_value(headers: &HeaderMap, name: &HeaderName) -> Option<Value> {
    let value = headers.get(name).filter(|value| !value.is_sensitive())?;
    value.to_str().ok().map(Value::from)
}
