//! Request matching, provider filtering and candidate ordering share a bounded evaluator.
use crate::{
    Candidate, Metrics, PolicyError, Provider, Request,
    policy::{Order, Policy, Selection, Strategy},
};
use gpmux_expression::{Expression, Kind, Number, Scalar, compare_numbers};
use std::cmp::Ordering;

#[derive(Clone, Copy)]
enum Scope {
    Request,
    Provider,
    Credential,
}

fn metric(name: &str) -> Option<fn(&Metrics) -> Option<u64>> {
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
            rule.when
                .validate(Kind::Bool, |name| kind(Scope::Request, name))
                .map_err(|reason| PolicyError {
                    field: format!("rules.{i}.when"),
                    reason: reason.into(),
                })?;
            validate_strategy(&rule.strategy, |field| {
                format!("rules.{i}.strategy.{field}")
            })?;
        }
        validate_strategy(&self.default, |field| format!("default.{field}"))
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

fn validate_strategy(
    strategy: &Strategy,
    path: impl Fn(&str) -> String,
) -> Result<(), PolicyError> {
    for (name, scope, selection) in [
        ("providers", Scope::Provider, &strategy.providers),
        ("credentials", Scope::Credential, &strategy.credentials),
    ] {
        let field = |key: &str| kind(scope, key);
        if let Some(filter) = &selection.filter {
            filter
                .validate(Kind::Bool, field)
                .map_err(|reason| PolicyError {
                    field: path(&format!("{name}.filter")),
                    reason: reason.into(),
                })?;
        }
        for (i, order) in selection.order.iter().enumerate() {
            order
                .expression()
                .validate(Kind::Number, field)
                .map_err(|reason| PolicyError {
                    field: path(&format!("{name}.order.{i}")),
                    reason: reason.into(),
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

impl Fields<'_> {
    fn get(&self, name: &str) -> Option<Scalar<'_>> {
        Some(match name {
            "caller.team" => Scalar::Text(self.request.team?),
            "request.model" => Scalar::Text(self.request.model?),
            "request.operation" => Scalar::Text(self.request.operation),
            "request.streaming" => Scalar::Bool(self.request.streaming),
            "provider.id" => Scalar::Text(self.provider?.id),
            "provider.pool" => Scalar::Text(self.provider?.pool),
            "provider.healthy" => Scalar::Bool(self.provider?.metrics.healthy),
            "credential.id" => Scalar::Text(self.credential?.credential_id),
            "credential.healthy" => Scalar::Bool(self.credential?.metrics.healthy),
            "conversion.path" => Scalar::Text(self.credential?.path),
            "conversion.lossless" => Scalar::Bool(self.credential?.lossless?),
            "session.affinity" => Scalar::Bool(self.credential?.session_affinity),
            _ => {
                let (prefix, key) = name.split_once('.')?;
                let metrics = match prefix {
                    "provider" => &self.provider?.metrics,
                    "credential" => &self.credential?.metrics,
                    _ => return None,
                };
                Scalar::Number(metric(key)?(metrics)?.into())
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

    /// Sort from the least significant key to the most significant one.
    /// Stable passes preserve earlier ties and evaluate each key once per candidate.
    pub fn sort(&self, fields: &mut [Fields<'_>]) {
        if self.order.is_empty() || fields.len() < 2 {
            return;
        }
        let mut keyed = Vec::with_capacity(fields.len());
        for order in self.order.iter().rev() {
            keyed.extend(fields.iter().map(|&f| (f, order.key(&f))));
            keyed.sort_by(|(_, a), (_, b)| match (a, b) {
                (Some(a), Some(b)) => match order {
                    Order::Asc(_) => compare_numbers(a, b),
                    Order::Desc(_) => compare_numbers(b, a),
                },
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            });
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

    pub fn key(&self, fields: &Fields<'_>) -> Option<Number> {
        self.expression().number(|name| fields.get(name))
    }
}
