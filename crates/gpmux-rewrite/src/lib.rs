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
//! cx.apply_with(Stage::Upstream, Direction::Request, Unit::Json { value: &mut request, event: None }, &facts);
//! assert_eq!(request["model"], "native");
//! let mut reply = json!({"model": "native"});
//! cx.apply_with(Stage::Client, Direction::Response, Unit::Json { value: &mut reply, event: None }, &facts);
//! assert_eq!(reply["model"], "alias");
//! ```
#![forbid(unsafe_code)]

mod condition;
mod edit;

pub use condition::Facts;
pub use gpmux_expression::Expression;

use edit::Compiled;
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

/// The shape of the rule determines which directions participate.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Rule {
    Paired {
        name: String,
        request: Edit,
        response: Edit,
    },
    Request {
        name: String,
        request: Edit,
    },
    Response {
        name: String,
        response: Edit,
    },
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

#[derive(Default)]
struct Plan {
    requests: [Vec<RequestRule>; 3],
    responses: [Vec<Compiled>; 3],
    count: usize,
}

struct RequestRule {
    id: usize,
    name: String,
    edit: Compiled,
    reply: Option<Compiled>,
}

#[derive(Clone, Default)]
pub struct Rules(Arc<Plan>);

impl Rules {
    pub fn new(rules: Vec<Rule>) -> Result<Self, Error> {
        let mut plan = Plan::default();
        for rule in rules {
            let (name, request, response) = match rule {
                Rule::Response { name, response } => {
                    let stage = response.stage as usize;
                    plan.responses[stage].push(
                        response
                            .compile(Direction::Response, None)
                            .map_err(|reason| Error { rule: name, reason })?,
                    );
                    continue;
                }
                Rule::Request { name, request } => (name, request, None),
                Rule::Paired {
                    name,
                    request,
                    response,
                } => (name, request, Some(response)),
            };
            let error = |reason| Error {
                rule: name.clone(),
                reason,
            };
            let stage = request.stage as usize;
            let reply = response
                .map(|edit| edit.compile(Direction::Response, Some(&request)))
                .transpose()
                .map_err(error)?;
            let edit = request.compile(Direction::Request, None).map_err(error)?;
            plan.requests[stage].push(RequestRule {
                id: plan.count,
                name,
                edit,
                reply,
            });
            plan.count += 1;
        }
        Ok(Self(Arc::new(plan)))
    }

    pub fn begin(&self) -> Context {
        Context {
            rules: self.clone(),
            changed: Vec::new(),
            seen: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct Applied {
    stage: Stage,
    index: usize,
    original: Option<Arc<Value>>,
}

/// A fork inherits the request edits that ran before the attempt.
#[derive(Clone)]
pub struct Context {
    rules: Rules,
    changed: Vec<Applied>,
    seen: Vec<bool>,
}

impl Context {
    pub fn fork(&self) -> Self {
        self.clone()
    }

    pub fn changed(&self) -> impl Iterator<Item = &str> {
        self.changed.iter().map(|entry| {
            self.rules.0.requests[entry.stage as usize][entry.index]
                .name
                .as_str()
        })
    }

    pub fn apply(&mut self, stage: Stage, direction: Direction, unit: Unit<'_>) -> bool {
        self.apply_with(stage, direction, unit, &Facts::default())
    }

    /// All configuration errors are resolved before execution.
    pub fn apply_with(
        &mut self,
        stage: Stage,
        direction: Direction,
        mut unit: Unit<'_>,
        facts: &Facts<'_>,
    ) -> bool {
        let plan = &self.rules.0;
        let mut changed = false;
        match direction {
            Direction::Request => {
                for (index, rule) in plan.requests[stage as usize].iter().enumerate() {
                    let mut original = None;
                    if !rule.edit.run(&mut unit, facts, false, None, &mut original) {
                        continue;
                    }
                    changed = true;
                    if self.seen.is_empty() {
                        self.seen.resize(plan.count, false);
                    }
                    if !std::mem::replace(&mut self.seen[rule.id], true) {
                        self.changed.push(Applied {
                            stage,
                            index,
                            original: rule.reply.as_ref().and_then(|r| r.capture(original)),
                        });
                    }
                }
            }
            Direction::Response => {
                for entry in self.changed.iter().rev() {
                    let rule = &plan.requests[entry.stage as usize][entry.index];
                    if let Some(reply) = &rule.reply
                        && reply.stage == stage
                    {
                        changed |=
                            reply.run(&mut unit, facts, true, entry.original.as_deref(), &mut None);
                    }
                }
                for edit in &plan.responses[stage as usize] {
                    changed |=
                        edit.run(&mut unit, facts, !self.changed.is_empty(), None, &mut None);
                }
            }
        }
        changed
    }
}
