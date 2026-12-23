//! Request matching, provider filtering and candidate ordering share a bounded evaluator.
use crate::{
    Candidate, Metrics, PolicyError, Provider, Request,
    policy::{Order, Policy, Rule, Select, Selection, Strategy},
};
use gpmux_expression::{Expression, Kind, Number, Scalar, compare_numbers};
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
    ProviderPool,
    ProviderHealthy,
    ProviderMetric(Metric),
    CredentialId,
    CredentialHealthy,
    CredentialMetric(Metric),
    ConversionPath,
    ConversionLossless,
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
            "provider.pool" => Self::ProviderPool,
            "provider.healthy" => Self::ProviderHealthy,
            "credential.id" => Self::CredentialId,
            "credential.healthy" => Self::CredentialHealthy,
            "conversion.path" => Self::ConversionPath,
            "conversion.lossless" => Self::ConversionLossless,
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
            Self::ProviderGroup(_)
            | Self::ProviderId
            | Self::ProviderPool
            | Self::ProviderHealthy
            | Self::ProviderMetric(_) => Scope::Provider,
            Self::UpstreamGroup(_)
            | Self::CredentialId
            | Self::CredentialHealthy
            | Self::CredentialMetric(_)
            | Self::ConversionPath
            | Self::ConversionLossless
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
            | Self::ProviderPool
            | Self::CredentialId
            | Self::ConversionPath => Kind::Text,
            Self::UserGroup(_)
            | Self::ModelGroup(_)
            | Self::ProviderGroup(_)
            | Self::UpstreamGroup(_)
            | Self::RequestStreaming
            | Self::ProviderHealthy
            | Self::CredentialHealthy
            | Self::ConversionLossless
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
        "estimated_calls" => |m| m.estimated_calls,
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

impl Policy {
    /// Check all rules, including unselected branches, when loading configuration.
    pub fn validate_expressions(&self) -> Result<(), PolicyError> {
        for (i, rule) in self.rules.iter().enumerate() {
            validate(&rule.when, Kind::Bool, Scope::Request, || {
                format!("rules.{i}.when")
            })?;
            validate_strategy(&rule.strategy, |field| {
                format!("rules.{i}.strategy.{field}")
            })?;
        }
        validate_strategy(&self.default, |field| format!("default.{field}"))
    }

    pub fn strategy(&self, request: &Request<'_>) -> &Strategy {
        self.rule(request)
            .map_or(&self.default, |rule| &rule.strategy)
    }

    /// The first matching rule, or none if the default strategy applies.
    pub fn rule(&self, request: &Request<'_>) -> Option<&Rule> {
        let fields = Fields {
            request,
            provider: None,
            credential: None,
        };
        self.rules
            .iter()
            .find(|rule| rule.when.test(|name| fields.get(name)))
    }
}

fn validate_strategy(
    strategy: &Strategy,
    path: impl Fn(&str) -> String,
) -> Result<(), PolicyError> {
    for (name, scope, selection) in [
        ("providers", Scope::Provider, &strategy.providers),
        ("credentials", Scope::Credential, &strategy.credentials),
    ] {
        if let Some(filter) = &selection.filter {
            validate(filter, Kind::Bool, scope, || {
                path(&format!("{name}.filter"))
            })?;
        }
        for (i, order) in selection.order.iter().enumerate() {
            validate(order.expression(), Kind::Number, scope, || {
                path(&format!("{name}.order.{i}"))
            })?;
        }
    }
    Ok(())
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

    pub(crate) fn target(&self) -> (Option<&'a str>, Option<&'a str>) {
        (
            self.provider.map(|p| p.id),
            self.credential.map(|c| c.credential_id),
        )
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
            Field::ProviderPool => Scalar::Text(self.provider?.pool),
            Field::ProviderHealthy => Scalar::Bool(self.provider?.metrics.healthy),
            Field::ProviderMetric(read) => Scalar::Number(read(&self.provider?.metrics)?.into()),
            Field::CredentialId => Scalar::Text(self.credential?.credential_id),
            Field::CredentialHealthy => Scalar::Bool(self.credential?.metrics.healthy),
            Field::CredentialMetric(read) => {
                Scalar::Number(read(&self.credential?.metrics)?.into())
            }
            Field::ConversionPath => Scalar::Text(self.credential?.path),
            Field::ConversionLossless => Scalar::Bool(self.credential?.lossless?),
            Field::SessionAffinity => Scalar::Bool(self.credential?.session_affinity),
        })
    }
}

impl Selection {
    pub fn matches(&self, fields: &Fields<'_>) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|expr| expr.test(|name| fields.get(name)))
    }

    /// A full target is never admitted. Weighted selection also drains targets of weight zero.
    pub(crate) fn admits(&self, fields: &Fields<'_>) -> bool {
        let metrics = fields.metrics();
        metrics.available_slots != Some(0)
            && !(matches!(self.select, Select::WeightedRandom) && metrics.weight == Some(0))
            && self.matches(fields)
    }

    /// Keep the items tied for first place in their original order.
    pub(crate) fn retain_best<T: Copy>(&self, items: &mut Vec<(T, Fields<'_>)>) {
        for order in &self.order {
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

    /// Sort from the least significant key to the most significant one.
    /// Stable passes preserve earlier ties and evaluate each key once per candidate.
    pub fn sort(&self, fields: &mut [Fields<'_>]) {
        if self.order.is_empty() || fields.len() < 2 {
            return;
        }
        let mut keyed = Vec::with_capacity(fields.len());
        for order in self.order.iter().rev() {
            keyed.extend(fields.iter().map(|&f| (f, order.key(&f))));
            keyed.sort_by(|(_, a), (_, b)| order.compare(a, b));
            for (dest, (f, _)) in fields.iter_mut().zip(keyed.drain(..)) {
                *dest = f;
            }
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
