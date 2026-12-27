//! Request matching, provider filtering and candidate ordering share a bounded evaluator.
use crate::{
    Candidate, Choice, Metrics, Order, Policy, PolicyError, Provider, Request, Scheduling,
    Selection,
};
use gyrcora_expression::{Expression, Kind, Number, Scalar, compare_numbers};
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    Request,
    Provider,
    Credential,
}

type Metric = fn(&Metrics) -> Option<u64>;

enum Field<'a> {
    User,
    Organization,
    UserGroup(&'a str),
    ModelGroup(&'a str),
    ProviderGroup(&'a str),
    UpstreamGroup(&'a str),
    RequestModel,
    RequestOperation,
    RequestStreaming,
    ProviderId,
    ProviderMetric(Metric),
    CredentialId,
    CredentialMetric(Metric),
    SessionAffinity,
}

impl<'a> Field<'a> {
    fn parse(name: &'a str) -> Option<Self> {
        Some(match name {
            "caller.user" => Self::User,
            "caller.organization" => Self::Organization,
            "request.model" => Self::RequestModel,
            "request.operation" => Self::RequestOperation,
            "request.streaming" => Self::RequestStreaming,
            "provider.id" => Self::ProviderId,
            "credential.id" => Self::CredentialId,
            "session.affinity" => Self::SessionAffinity,
            _ => match name.split_once('.')? {
                ("caller", key) => Self::UserGroup(key.strip_prefix("groups.")?),
                ("model", key) => Self::ModelGroup(key.strip_prefix("groups.")?),
                ("upstream", key) => Self::UpstreamGroup(key.strip_prefix("groups.")?),
                ("provider", key) => match key.strip_prefix("groups.") {
                    Some(id) => Self::ProviderGroup(id),
                    None => Self::ProviderMetric(metric(key)?),
                },
                ("credential", key) => Self::CredentialMetric(metric(key)?),
                _ => return None,
            },
        })
    }

    fn scope(&self) -> Scope {
        match self {
            Self::UserGroup(_)
            | Self::ModelGroup(_)
            | Self::User
            | Self::Organization
            | Self::RequestModel
            | Self::RequestOperation
            | Self::RequestStreaming => Scope::Request,
            Self::ProviderGroup(_) | Self::ProviderId | Self::ProviderMetric(_) => Scope::Provider,
            Self::UpstreamGroup(_)
            | Self::CredentialId
            | Self::CredentialMetric(_)
            | Self::SessionAffinity => Scope::Credential,
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Self::User
            | Self::Organization
            | Self::RequestModel
            | Self::RequestOperation
            | Self::ProviderId
            | Self::CredentialId => Kind::Text,
            Self::UserGroup(_)
            | Self::ModelGroup(_)
            | Self::ProviderGroup(_)
            | Self::UpstreamGroup(_)
            | Self::RequestStreaming
            | Self::SessionAffinity => Kind::Bool,
            Self::ProviderMetric(_) | Self::CredentialMetric(_) => Kind::Number,
        }
    }
}

fn metric(name: &str) -> Option<Metric> {
    Some(match name {
        "weight" => |m| m.weight,
        "active_requests" => |m| m.active_requests,
        "available_slots" => |m| m.available_slots,
        "first_token_millis" => |m| m.first_token_millis,
        "remaining_quota" => |m| m.remaining_quota,
        "quota_reset_millis" => |m| m.quota_reset_millis,
        _ => return None,
    })
}

fn validate(
    expression: &Expression,
    expected: Kind,
    scope: Scope,
    path: impl FnOnce() -> String,
) -> Result<(), PolicyError> {
    expression
        .validate(expected, |name| {
            Field::parse(name)
                .filter(|field| field.scope() <= scope)
                .map(|field| field.kind())
        })
        .map_err(|reason| PolicyError {
            field: path(),
            reason: reason.into(),
        })
}

impl Scheduling {
    /// Check every rule when loading configuration.
    pub fn validate(&self) -> Result<(), PolicyError> {
        validate_selections("", &self.providers, &self.credentials)?;
        for (i, rule) in self.rules.iter().enumerate() {
            let at = format!("rules.{i}.");
            if let Some(when) = &rule.when {
                validate(when, Kind::Bool, Scope::Request, || format!("{at}when"))?;
            }
            validate_selections(&at, &rule.providers, &rule.credentials)?;
        }
        Ok(())
    }

    /// The settings for all requests, changed by the first rule that matches.
    pub fn policy(&self, request: &Request<'_>) -> Policy<'_> {
        let fields = Fields {
            request,
            provider: None,
            credential: None,
        };
        let rule = self.rules.iter().find(|rule| {
            let when = rule.when.as_ref();
            !rule.disabled && when.is_none_or(|when| when.test(|name| fields.get(name)))
        });
        Policy {
            prefer_session: rule
                .and_then(|rule| rule.prefer_session)
                .unwrap_or(self.prefer_session),
            on_capacity: rule
                .and_then(|rule| rule.on_capacity.as_ref())
                .unwrap_or(&self.on_capacity),
            on_failure: rule
                .and_then(|rule| rule.on_failure)
                .unwrap_or(self.on_failure),
            attempts: rule.and_then(|rule| rule.attempts),
            providers: self
                .providers
                .overridden_by(rule.map(|rule| &rule.providers)),
            credentials: self
                .credentials
                .overridden_by(rule.map(|rule| &rule.credentials)),
        }
    }
}

fn validate_selections(
    at: &str,
    providers: &Selection,
    credentials: &Selection,
) -> Result<(), PolicyError> {
    for (name, scope, selection) in [
        ("providers", Scope::Provider, providers),
        ("credentials", Scope::Credential, credentials),
    ] {
        if let Some(filter) = &selection.filter {
            validate(filter, Kind::Bool, scope, || format!("{at}{name}.filter"))?;
        }
        for (i, order) in selection.order.iter().enumerate() {
            validate(order.expression(), Kind::Number, scope, || {
                format!("{at}{name}.order.{i}")
            })?;
        }
    }
    Ok(())
}

impl Selection {
    fn overridden_by<'a>(&'a self, rule: Option<&'a Self>) -> Choice<'a> {
        Choice {
            filter: rule
                .and_then(|rule| rule.filter.as_ref())
                .or(self.filter.as_ref()),
            order: rule
                .map(|rule| rule.order.as_slice())
                .filter(|order| !order.is_empty())
                .unwrap_or(&self.order),
        }
    }
}

/// Read-only projection for evaluating one candidate at a time.
#[derive(Clone, Copy)]
pub struct Fields<'a> {
    pub request: &'a Request<'a>,
    pub provider: Option<&'a Provider<'a>>,
    pub credential: Option<&'a Candidate<'a>>,
}

impl<'a> Fields<'a> {
    pub(crate) fn metrics(&self) -> Metrics {
        self.credential
            .map(|c| c.metrics)
            .or(self.provider.map(|p| p.metrics))
            .unwrap_or_default()
    }

    fn get(&self, name: &str) -> Option<Scalar<'_>> {
        Some(match Field::parse(name)? {
            Field::User => Scalar::Text(self.request.user),
            Field::Organization => Scalar::Text(self.request.organization?),
            Field::UserGroup(g) => Scalar::Bool(self.request.user_groups.contains(&g)),
            Field::ModelGroup(g) => Scalar::Bool(self.request.model_groups.contains(&g)),
            Field::ProviderGroup(g) => Scalar::Bool(self.provider?.groups.contains(&g)),
            Field::UpstreamGroup(g) => Scalar::Bool(self.credential?.upstream_groups.contains(&g)),
            Field::RequestModel => Scalar::Text(self.request.model?),
            Field::RequestOperation => Scalar::Text(self.request.operation),
            Field::RequestStreaming => Scalar::Bool(self.request.streaming),
            Field::ProviderId => Scalar::Text(self.provider?.id),
            Field::ProviderMetric(read) => Scalar::Number(read(&self.provider?.metrics)?.into()),
            Field::CredentialId => Scalar::Text(self.credential?.credential_id),
            Field::CredentialMetric(read) => {
                Scalar::Number(read(&self.credential?.metrics)?.into())
            }
            Field::SessionAffinity => Scalar::Bool(self.credential?.session_affinity),
        })
    }
}

impl Choice<'_> {
    pub fn matches(&self, fields: &Fields<'_>) -> bool {
        self.filter
            .is_none_or(|expr| expr.test(|name| fields.get(name)))
    }

    /// A full target is never admitted, nor one of weight zero.
    pub(crate) fn admits(&self, fields: &Fields<'_>) -> bool {
        let metrics = fields.metrics();
        metrics.available_slots != Some(0) && metrics.weight != Some(0) && self.matches(fields)
    }

    /// Keep the items tied for first place in their original order.
    pub(crate) fn retain_best<T: Copy>(&self, items: &mut Vec<(T, Fields<'_>)>) {
        for order in self.order {
            if items.len() < 2 {
                return;
            }
            let mut best = None;
            let mut kept = 0;
            for i in 0..items.len() {
                let key = order.key(&items[i].1);
                match best.as_ref().map(|best| order.compare(&key, best)) {
                    Some(Ordering::Greater) => continue,
                    Some(Ordering::Equal) => {}
                    Some(Ordering::Less) | None => {
                        best = Some(key);
                        kept = 0;
                    }
                }
                items[kept] = items[i];
                kept += 1;
            }
            items.truncate(kept);
        }
    }
}

impl Order {
    fn expression(&self) -> &Expression {
        match self {
            Self::Asc(expr) | Self::Desc(expr) => expr,
        }
    }

    fn compare(&self, a: &Option<Number>, b: &Option<Number>) -> Ordering {
        match (a, b) {
            (Some(a), Some(b)) => match self {
                Self::Asc(_) => compare_numbers(a, b),
                Self::Desc(_) => compare_numbers(b, a),
            },
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }

    pub fn key(&self, fields: &Fields<'_>) -> Option<Number> {
        self.expression().number(|name| fields.get(name))
    }
}
