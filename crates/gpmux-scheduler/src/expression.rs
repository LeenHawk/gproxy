//! Request matching, provider filtering and candidate ordering share a bounded evaluator.
use crate::{
    Candidate, Metrics, PolicyError, Provider, Request,
    policy::{Metric, Order, Policy, Selection, Strategy},
};
use gpmux_expression::{Expression, Kind, Number, Value, compare_numbers};
use std::cmp::Ordering;

#[derive(Clone, Copy)]
enum Scope {
    Request,
    Provider,
    Credential,
}

fn metric(name: &str) -> Option<Metric> {
    Some(match name {
        "weight" => Metric::Weight,
        "active_requests" => Metric::ActiveRequests,
        "available_slots" => Metric::AvailableSlots,
        "first_token_millis" => Metric::FirstTokenMillis,
        "remaining_quota" => Metric::RemainingQuota,
        "quota_reset_millis" => Metric::QuotaResetMillis,
        "estimated_calls" => Metric::EstimatedCalls,
        _ => return None,
    })
}

fn kind(scope: Scope, name: &str) -> Option<Kind> {
    let provider = !matches!(scope, Scope::Request);
    let credential = matches!(scope, Scope::Credential);
    match name {
        "caller.team" | "request.model" | "request.operation" => Some(Kind::Text),
        "request.streaming" => Some(Kind::Bool),
        "provider.id" | "provider.pool" if provider => Some(Kind::Text),
        "provider.healthy" if provider => Some(Kind::Bool),
        "credential.id" | "conversion.path" if credential => Some(Kind::Text),
        "credential.healthy" | "conversion.lossless" | "session.affinity" if credential => {
            Some(Kind::Bool)
        }
        _ => {
            let (prefix, key) = name.split_once('.')?;
            if (provider && prefix == "provider") || (credential && prefix == "credential") {
                metric(key).map(|_| Kind::Number)
            } else {
                None
            }
        }
    }
}

impl Policy {
    /// Check all rules, including unselected branches, when loading configuration.
    pub fn validate_expressions(&self) -> Result<(), PolicyError> {
        for (i, rule) in self.rules.iter().enumerate() {
            check(
                &rule.when,
                Kind::Bool,
                Scope::Request,
                format!("rules.{i}.when"),
            )?;
            validate_strategy(&rule.strategy, &format!("rules.{i}.strategy"))?;
        }
        validate_strategy(&self.default, "default")
    }

    pub fn strategy(&self, request: &Request<'_>) -> &Strategy {
        let fields = Fields {
            request,
            provider: None,
            credential: None,
        };
        self.rules
            .iter()
            .find(|rule| rule.when.test(|name| fields.get(name)))
            .map_or(&self.default, |rule| &rule.strategy)
    }
}

fn check(
    expr: &Expression,
    expected: Kind,
    scope: Scope,
    field: String,
) -> Result<(), PolicyError> {
    expr.validate(expected, |name| kind(scope, name))
        .map_err(|reason| PolicyError {
            field,
            reason: reason.into(),
        })
}

fn validate_strategy(strategy: &Strategy, path: &str) -> Result<(), PolicyError> {
    for (name, scope, selection) in [
        ("providers", Scope::Provider, &strategy.providers),
        ("credentials", Scope::Credential, &strategy.credentials),
    ] {
        if let Some(filter) = &selection.filter {
            check(filter, Kind::Bool, scope, format!("{path}.{name}.filter"))?;
        }
        for (i, order) in selection.order.iter().enumerate() {
            check(
                order.expression(),
                Kind::Number,
                scope,
                format!("{path}.{name}.order.{i}"),
            )?;
        }
    }
    Ok(())
}

/// Read-only projection for evaluating one candidate at a time.
pub struct Fields<'a> {
    pub request: &'a Request<'a>,
    pub provider: Option<&'a Provider<'a>>,
    pub credential: Option<&'a Candidate<'a>>,
}

impl Fields<'_> {
    fn get(&self, name: &str) -> Option<Value> {
        Some(match name {
            "caller.team" => self.request.team?.into(),
            "request.model" => self.request.model?.into(),
            "request.operation" => self.request.operation.into(),
            "request.streaming" => self.request.streaming.into(),
            "provider.id" => self.provider?.id.into(),
            "provider.pool" => self.provider?.pool.into(),
            "provider.healthy" => self.provider?.metrics.healthy.into(),
            "credential.id" => self.credential?.credential_id.into(),
            "credential.healthy" => self.credential?.metrics.healthy.into(),
            "conversion.path" => self.credential?.path.into(),
            "conversion.lossless" => self.credential?.lossless?.into(),
            "session.affinity" => self.credential?.session_affinity.into(),
            _ => {
                let (prefix, key) = name.split_once('.')?;
                let metrics: &Metrics<'_> = match prefix {
                    "provider" => &self.provider?.metrics,
                    "credential" => &self.credential?.metrics,
                    _ => return None,
                };
                let requested = metric(key)?;
                metrics
                    .values
                    .iter()
                    .find(|(m, _)| *m == requested)?
                    .1
                    .into()
            }
        })
    }
}

impl Selection {
    pub fn matches(&self, fields: &Fields<'_>) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|expr| expr.test(|name| fields.get(name)))
    }

    /// Compare in declaration order. A tie leaves selection to the configured chooser.
    pub fn compare(&self, left: &Fields<'_>, right: &Fields<'_>) -> Ordering {
        for order in &self.order {
            let result = match (order.key(left), order.key(right)) {
                (Some(a), Some(b)) => match order {
                    Order::Asc(_) => compare_numbers(&a, &b),
                    Order::Desc(_) => compare_numbers(&b, &a),
                },
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            };
            if !result.is_eq() {
                return result;
            }
        }
        Ordering::Equal
    }
}

impl Order {
    fn expression(&self) -> &Expression {
        match self {
            Self::Asc(expr) | Self::Desc(expr) => expr,
        }
    }

    pub fn key(&self, fields: &Fields<'_>) -> Option<Number> {
        self.expression().number(|name| fields.get(name))
    }
}
