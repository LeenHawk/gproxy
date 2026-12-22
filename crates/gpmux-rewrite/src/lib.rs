//! Rewrite the selected upstream's standard request before channel preparation and
//! its normalized response before client conversion. Both directions share one context.
//!
//! ```
//! use gpmux_rewrite::{Direction, Facts, Rule, Rules, Unit};
//! use serde_json::json;
//!
//! let rules: Vec<Rule> = serde_json::from_value(json!([{
//!     "name": "alias",
//!     "request": {"target": {"json": {"path": "model"}},
//!                 "when": "request.model == \"alias\"", "action": {"set": "native"}}
//! }, {
//!     "name": "restore_model",
//!     "response": {"target": {"json": {"path": "model"}},
//!                  "when": "changed.alias && response.status == 200", "action": {"restore": "alias"}}
//! }])).unwrap();
//! let mut cx = Rules::new(rules).unwrap().begin();
//! let facts = Facts { model: Some("alias"), status: Some(200), ..Facts::default() };
//! let mut request = json!({"model": "alias"});
//! cx.apply_with(Direction::Request, Unit::Json { value: &mut request, event: None }, &facts);
//! assert_eq!(request["model"], "native");
//! let mut reply = json!({"model": "native"});
//! cx.apply_with(Direction::Response, Unit::Json { value: &mut reply, event: None }, &facts);
//! assert_eq!(reply["model"], "alias");
//! ```
#![forbid(unsafe_code)]

mod condition;
mod edit;
mod state;

pub use state::Attempt;
use state::{Inputs, Record, State};

pub use condition::Facts;
pub use gpmux_expression::Expression;

use edit::Compiled;
use http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Request,
    Response,
}

/// The shape of the rule determines which directions participate.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Rule {
    Request { name: String, request: Edit },
    Response { name: String, response: Edit },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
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
    /// Save a JSON field under this rule's name without mutating the message.
    Capture,
    /// Copy a previously captured JSON field from this exchange or a published step.
    SetFrom(String),
    /// Restore a value only if it echoes the named replacement.
    Restore(String),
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

#[derive(Default)]
struct Plan {
    request: Vec<Compiled>,
    response: Vec<Compiled>,
    request_json: bool,
    response_json: bool,
}

#[derive(Clone, Default)]
pub struct Rules(Arc<Plan>);

impl Rules {
    pub fn new(rules: Vec<Rule>) -> Result<Self, Error> {
        let mut plan = Plan::default();
        let mut names = std::collections::HashSet::new();
        for rule in rules {
            let (name, direction, edit) = match rule {
                Rule::Request { name, request } => (name, Direction::Request, request),
                Rule::Response { name, response } => (name, Direction::Response, response),
            };
            let name: Arc<str> = name.into();
            if !state::identifier(&name) || !names.insert(name.clone()) {
                return Err(Error {
                    rule: name.to_string(),
                    reason: "invalid or duplicate rule name",
                });
            }
            let edit = edit
                .compile(direction, name.clone())
                .map_err(|reason| Error {
                    rule: name.to_string(),
                    reason,
                })?;
            let (list, json) = match direction {
                Direction::Request => (&mut plan.request, &mut plan.request_json),
                Direction::Response => (&mut plan.response, &mut plan.response_json),
            };
            *json |= edit.is_json();
            list.push(edit);
        }
        Ok(Self(Arc::new(plan)))
    }

    /// Standalone exchange without dependencies on other calls.
    pub fn begin(&self) -> Context {
        Context::new(self.clone(), None)
    }
}

/// One physical exchange or WebSocket turn. Each unit sees earlier edits in order.
pub struct Context {
    rules: Rules,
    state: State,
    request_changed: bool,
}

impl Context {
    fn new(rules: Rules, inputs: Option<Inputs>) -> Self {
        Self {
            rules,
            state: State {
                inputs,
                ..State::default()
            },
            request_changed: false,
        }
    }

    pub fn needs_json(&self, direction: Direction) -> bool {
        match direction {
            Direction::Request => self.rules.0.request_json,
            Direction::Response => self.rules.0.response_json,
        }
    }

    pub fn changed(&self) -> impl Iterator<Item = &str> {
        self.state.local.changes.iter().map(AsRef::as_ref)
    }

    pub fn apply(&mut self, direction: Direction, unit: Unit<'_>) -> bool {
        self.apply_with(direction, unit, &Facts::default())
    }

    pub fn apply_with(
        &mut self,
        direction: Direction,
        mut unit: Unit<'_>,
        facts: &Facts<'_>,
    ) -> bool {
        let edits = match direction {
            Direction::Request => &self.rules.0.request,
            Direction::Response => &self.rules.0.response,
        };
        let mut changed = false;
        for edit in edits {
            let mut original = None;
            let applied = edit.run(
                &mut unit,
                facts,
                self.request_changed,
                &self.state,
                &mut original,
            );
            if applied {
                changed = true;
                self.request_changed |= direction == Direction::Request;
                let replacement = edit.replacement(&self.state);
                self.state
                    .local
                    .record(edit.name.clone(), original, replacement);
            } else if let Some(value) = original {
                self.state
                    .local
                    .values
                    .insert(edit.name.clone(), Record::Captured(Arc::new(value)));
            }
        }
        changed
    }
}
