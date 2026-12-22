//! Native-message rewrites at the client, upstream and wire boundaries.
//!
//! ```
//! use gpmux_rewrite::{Direction, Facts, Rule, Rules, Stage, Unit};
//! use serde_json::json;
//!
//! let rule: Rule = serde_json::from_value(json!({
//!     "name": "model-alias",
//!     "request": {"stage": "upstream", "target": {"json": {"path": "model"}},
//!                 "when": "request.model == \"alias\"", "action": {"set": "native"}},
//!     "response": {"stage": "client", "target": {"json": {"path": "model"}},
//!                  "when": "request.changed && response.status == 200", "action": "restore"}
//! })).unwrap();
//! let mut cx = Rules::new(vec![rule]).unwrap().begin();
//! let facts = Facts { model: Some("alias"), status: Some(200), ..Facts::default() };
//! let mut request = json!({"model": "alias"});
//! cx.apply_with(Stage::Upstream, Direction::Request, Unit::Json { value: &mut request, event: None }, &facts).unwrap();
//! assert_eq!(request["model"], "native");
//! let mut reply = json!({"model": "native"});
//! cx.apply_with(Stage::Client, Direction::Response, Unit::Json { value: &mut reply, event: None }, &facts).unwrap();
//! assert_eq!(reply["model"], "alias");
//! ```
#![forbid(unsafe_code)]

mod condition;
mod edit;

pub use condition::Facts;
pub use gpmux_expression::Expression;

use http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The caller's dialect, outside conversion.
    Client,
    /// The standard operation consumed or produced by a channel.
    Upstream,
    /// The channel's network representation, before signing or after receipt.
    Wire,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Request,
    Response,
}

/// Supplying both edits ties the response to a real change in this request.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    pub request: Option<Edit>,
    pub response: Option<Edit>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub stage: Stage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<Expression>,
    pub target: Target,
    pub action: Action,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    /// Dot paths accept object keys, array indexes and single-level wildcards.
    Json {
        path: String,
        event: Option<String>,
    },
    Header(String),
    Query(String),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Set(Value),
    Replace {
        from: Value,
        to: Value,
    },
    Remove,
    /// Restore an echoed replacement only when this request changed the original.
    Restore,
}

/// Supply one decoded record at a time. Never split on transport chunk boundaries.
pub enum Unit<'a> {
    Json {
        value: &'a mut Value,
        event: Option<&'a str>,
    },
    Headers(&'a mut HeaderMap),
    Query(&'a mut Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub rule: String,
    pub reason: &'static str,
}

#[derive(Clone, Default)]
pub struct Rules(Arc<[Rule]>);

impl Rules {
    pub fn new(rules: Vec<Rule>) -> Result<Self, Error> {
        for rule in &rules {
            rule.validate().map_err(|reason| rule.error(reason))?;
            if let Some(edit) = &rule.request {
                edit.validate_when(Direction::Request, false)
                    .map_err(|e| rule.error(e))?;
            }
            if let Some(edit) = &rule.response {
                edit.validate_when(Direction::Response, rule.request.is_some())
                    .map_err(|e| rule.error(e))?;
            }
        }
        Ok(Self(rules.into()))
    }

    /// Start a fresh request or turn. A response retains the same rule revision.
    pub fn begin(&self) -> Context {
        Context {
            rules: self.clone(),
            changed: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct Applied {
    rule: usize,
    original: Option<Value>,
}

/// Keep only the original value needed for a linked response.
/// The context is private to one request branch and is never serialized.
pub struct Context {
    rules: Rules,
    changed: Vec<Applied>,
}

impl Context {
    /// Fork after client edits for each attempt, then again for each physical exchange.
    /// Keep the winning branch for client responses. Discard failed branches.
    pub fn fork(&self) -> Self {
        Self {
            rules: self.rules.clone(),
            changed: self.changed.clone(),
        }
    }

    pub fn changed(&self) -> impl Iterator<Item = &str> {
        self.changed
            .iter()
            .map(|entry| self.rules.0[entry.rule].name.as_str())
    }

    pub fn apply(
        &mut self,
        stage: Stage,
        direction: Direction,
        unit: Unit<'_>,
    ) -> Result<bool, Error> {
        self.apply_with(stage, direction, unit, &Facts::default())
    }

    pub fn apply_with(
        &mut self,
        stage: Stage,
        direction: Direction,
        mut unit: Unit<'_>,
        facts: &Facts<'_>,
    ) -> Result<bool, Error> {
        let mut changed = false;
        let rules = &self.rules.0;
        match direction {
            Direction::Request => {
                for (i, rule) in rules.iter().enumerate() {
                    let Some(edit) = &rule.request else { continue };
                    if edit.stage != stage || !edit.matches(direction, &unit, facts, false, None) {
                        continue;
                    }
                    let capture = rule
                        .response
                        .as_ref()
                        .is_some_and(|e| matches!(e.action, Action::Restore) || e.when.is_some());
                    let original = if capture {
                        match &edit.action {
                            Action::Replace { from, .. } => Some(from.clone()),
                            _ => edit.original(&unit),
                        }
                    } else {
                        None
                    };
                    if edit
                        .apply(&mut unit, &edit.action)
                        .map_err(|e| rule.error(e))?
                    {
                        changed = true;
                        if !self.changed.iter().any(|entry| entry.rule == i) {
                            self.changed.push(Applied { rule: i, original });
                        }
                    }
                }
            }
            Direction::Response => {
                // Unwind in reverse request order. Keep captures for subsequent events.
                for entry in self.changed.iter().rev() {
                    let rule = &rules[entry.rule];
                    let Some(edit) = &rule.response else { continue };
                    if edit.stage != stage {
                        continue;
                    }
                    if !edit.matches(direction, &unit, facts, true, entry.original.as_ref()) {
                        continue;
                    }
                    let inverse;
                    let action = match &edit.action {
                        Action::Restore => {
                            let Some(original) = &entry.original else {
                                continue;
                            };
                            let Some(Action::Replace { to, .. } | Action::Set(to)) =
                                rule.request.as_ref().map(|r| &r.action)
                            else {
                                continue;
                            };
                            inverse = Action::Replace {
                                from: to.clone(),
                                to: original.clone(),
                            };
                            &inverse
                        }
                        other => other,
                    };
                    changed |= edit.apply(&mut unit, action).map_err(|e| rule.error(e))?;
                }
                for rule in rules.iter().filter(|rule| rule.request.is_none()) {
                    if let Some(edit) = &rule.response
                        && edit.stage == stage
                        && edit.matches(direction, &unit, facts, !self.changed.is_empty(), None)
                    {
                        changed |= edit
                            .apply(&mut unit, &edit.action)
                            .map_err(|e| rule.error(e))?;
                    }
                }
            }
        }
        Ok(changed)
    }
}
