//! Rewrite the selected upstream's standard request before channel preparation and
//! its normalized response before client conversion. Both directions share one context.
//!
//! ```
//! use gyrcora_rewrite::{Direction, Facts, Rule, Rules, Unit};
//! use serde_json::json;
//!
//! let rules: Vec<Rule> = serde_json::from_value(json!([{
//!     "name": "alias",
//!     "request": {"targets": [{"json": {"path": "model"}}],
//!                 "when": "request.model == \"alias\"", "action": {"set": "native"}}
//! }, {
//!     "name": "restore_model",
//!     "response": {"targets": [{"json": {"path": "model"}}],
//!                  "when": "changed.alias && response.status == 200", "action": {"restore": "alias"}}
//! }])).unwrap();
//! let mut cx = Rules::new(rules).unwrap().begin();
//! let facts = Facts { model: Some("alias"), status: Some(200), ..Facts::default() };
//! let mut request = json!({"model": "alias"});
//! cx.apply_with(Direction::Request, Unit::json(&mut request, None), &facts);
//! assert_eq!(request["model"], "native");
//! let mut reply = json!({"model": "native"});
//! cx.apply_with(Direction::Response, Unit::json(&mut reply, None), &facts);
//! assert_eq!(reply["model"], "alias");
//! ```
#![forbid(unsafe_code)]

mod condition;
mod edit;
mod prompt;
mod state;

pub use state::{Attempt, CallerHeaders};
use state::{Inputs, State};

pub use condition::Facts;
use condition::Seen;
pub use gyrcora_expression::Expression;

use edit::{Compiled, Effect};
use http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Request,
    Response,
}

/// The shape of the rule determines which directions participate.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "RewriteRule"))]
pub enum Rule {
    Request { name: String, request: Edit },
    Response { name: String, response: Edit },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(rename = "RewriteEdit", optional_fields)
)]
pub struct Edit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<Expression>,
    /// A JMESPath expression on the JSON record being edited, which has to yield true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The fields to edit, all of one kind.
    pub targets: Vec<Target>,
    pub action: Action,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "RewriteTarget"))]
pub enum Target {
    /// Dot paths accept object keys, array indexes and single-level wildcards.
    Json {
        path: String,
        event: Option<String>,
    },
    /// The whole body or stream event.
    Body,
    Header(String),
    Query(String),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "RewriteAction"))]
pub enum Action {
    Set(Value),
    Replace {
        from: Value,
        to: Value,
    },
    /// Replace every match of a regular expression within text. `$1` and `${name}`
    /// in the replacement stand for groups of the match.
    ReplaceMatch {
        pattern: String,
        with: String,
    },
    /// Merge an object into the one at the path, or add an entry to a header that is a
    /// list separated by commas.
    Merge(Value),
    /// The steps of a JSON Patch (RFC 6902) for the whole body. They apply together or not at all.
    JsonPatch(Value),
    /// Add text to the system prompt, in the format of the request.
    SystemText(SystemText),
    /// Mark a place up to which the upstream should cache the prompt.
    CacheBreakpoint(CacheBreakpoint),
    /// Put a value into a list, before the entry at the index that ends the path.
    Insert(Value),
    Remove,
    /// Save a JSON field under this rule's name without mutating the message.
    Capture,
    /// Copy a previously captured JSON field from this exchange or a published step.
    SetFrom(String),
    /// Restore a value only if it echoes the named replacement.
    Restore(String),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SystemText {
    pub text: String,
    pub position: TextPosition,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum TextPosition {
    Prepend,
    Append,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CacheBreakpoint {
    pub target: CacheTarget,
    /// Counted from 1, or from the end if negative. None is the last one.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub index: Option<i64>,
    /// `5m` or `1h` for Claude, `30m` or `12h` for OpenAI.
    pub ttl: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CacheTarget {
    Global,
    System,
    Message,
    Tools,
}

/// Supply one decoded record at a time. Never split on transport chunk boundaries.
pub enum Unit<'a> {
    Json {
        value: &'a mut Value,
        /// None for a whole body. An event without a name has an empty one.
        event: Option<&'a str>,
        /// The record as it was sent, if at hand.
        text: Option<Cow<'a, str>>,
    },
    /// A body that is text but not JSON.
    Text(&'a mut String),
    Headers(&'a mut HeaderMap),
    Query(&'a mut Option<String>),
}

impl<'a> Unit<'a> {
    pub fn json(value: &'a mut Value, event: Option<&'a str>) -> Self {
        Self::Json {
            value,
            event,
            text: None,
        }
    }
}

/// What conditions see of a header with a credential: the scheme and a digest, enough
/// to recognize a known value.
pub fn masked(value: &str) -> String {
    let (scheme, secret) = value
        .split_once(' ')
        .filter(|(scheme, _)| ["bearer", "basic"].contains(&&*scheme.to_ascii_lowercase()))
        .map_or(("", value), |(scheme, _)| value.split_at(scheme.len() + 1));
    let digest: String = Sha256::digest(secret)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{scheme}sha256:{digest}")
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub rule: String,
    pub reason: &'static str,
}

/// Compiled once in execution order. Clones and selections share the edits.
#[derive(Clone, Default)]
pub struct Rules(Arc<[Arc<Compiled>]>);

impl Rules {
    pub fn new(rules: Vec<Rule>) -> Result<Self, Error> {
        let mut edits = Vec::with_capacity(rules.len());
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
            edits.push(Arc::new(edit));
        }
        Ok(Self(edits.into()))
    }

    /// Keep the named rules, in the order given. Names must be distinct.
    pub fn select(&self, names: &[&str]) -> Result<Self, Error> {
        names
            .iter()
            .map(|&name| {
                self.0
                    .iter()
                    .find(|edit| *edit.name == *name)
                    .cloned()
                    .ok_or_else(|| Error {
                        rule: name.into(),
                        reason: "unknown rule",
                    })
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn edits(&self, direction: Direction) -> impl Iterator<Item = &Compiled> {
        self.0
            .iter()
            .map(AsRef::as_ref)
            .filter(move |edit| edit.direction == direction)
    }

    /// Keep the headers that any of these conditions reads. Supply them as they were
    /// sent. Those named secret are kept as [`masked`] values.
    pub fn caller_headers(
        &self,
        headers: &HeaderMap,
        secret: impl Fn(&str) -> bool,
    ) -> CallerHeaders {
        let mut kept = Default::default();
        if self.0.iter().any(|edit| edit.reads_caller()) {
            let headers: Vec<_> = headers
                .iter()
                .filter_map(|(name, value)| {
                    let text = value.to_str().ok()?;
                    let hidden = value.is_sensitive() || secret(name.as_str());
                    Some((
                        name.clone(),
                        if hidden {
                            masked(text)
                        } else {
                            text.to_owned()
                        },
                    ))
                })
                .collect();
            for edit in self.0.iter() {
                edit.keep(&Seen::Caller(&headers), &mut kept);
            }
        }
        CallerHeaders((!kept.is_empty()).then(|| Arc::new(kept)))
    }

    /// Standalone exchange without dependencies on other calls.
    pub fn begin(&self) -> Context {
        self.begin_for(&CallerHeaders::default())
    }

    pub fn begin_for(&self, caller: &CallerHeaders) -> Context {
        Context::new(self.clone(), caller.clone(), None)
    }
}

/// One physical exchange or WebSocket turn. Each unit sees earlier edits in order.
pub struct Context {
    rules: Rules,
    state: State,
    request_changed: bool,
}

impl Context {
    fn new(rules: Rules, caller: CallerHeaders, inputs: Option<Inputs>) -> Self {
        Self {
            rules,
            state: State {
                inputs,
                caller,
                ..State::default()
            },
            request_changed: false,
        }
    }

    /// Whether decoding a body could lead to an edit or a capture, given the same facts.
    /// A request is also decoded for the conditions that read it later on.
    pub fn needs_json(&self, direction: Direction, facts: &Facts<'_>) -> bool {
        self.rules.0.iter().any(|edit| {
            let decodes = edit.direction == direction && edit.is_json()
                || direction == Direction::Request && edit.reads_request();
            decodes && edit.may_match(facts, self.request_changed, &self.state)
        })
    }

    /// Whether an edit could change the text of a body, given the same facts.
    pub fn needs_text(&self, direction: Direction, facts: &Facts<'_>) -> bool {
        self.rules
            .edits(direction)
            .any(|edit| edit.is_text() && edit.may_match(facts, self.request_changed, &self.state))
    }

    /// Keep the fields of the decoded request that later conditions read. Call this
    /// before the first edit, whenever [`Self::needs_json`] had the request decoded.
    pub fn observe_request(&mut self, body: &Value) {
        self.observe(&Seen::Request(body));
    }

    /// Keep the headers of the reply that conditions read. Call this before
    /// [`Self::needs_json`] for the reply. Until then no condition on it is ruled out.
    pub fn observe_reply(&mut self, headers: &HeaderMap) {
        self.observe(&Seen::Reply(headers));
        self.state.replied = true;
    }

    fn observe(&mut self, seen: &Seen<'_>) {
        for edit in self.rules.0.iter() {
            edit.keep(seen, &mut self.state.known);
        }
    }

    /// Keep the facts that conditions on streamed response records read, so the
    /// stream can outlive them. Pass those records to [`Self::apply`].
    pub fn retain(&mut self, facts: &Facts<'_>) {
        let mut known = Default::default();
        for edit in self.rules.edits(Direction::Response) {
            if edit.is_json() {
                edit.retain(facts, self.request_changed, &self.state, &mut known);
            }
        }
        self.state.known.extend(known);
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
        let mut changed = false;
        let mut seen = None;
        for edit in self.rules.edits(direction) {
            match edit.run(
                &mut unit,
                &mut seen,
                facts,
                self.request_changed,
                &self.state,
            ) {
                Effect::Unchanged => {}
                Effect::Captured(value) => self.state.local.capture(edit.name.clone(), value),
                Effect::Changed { original } => {
                    changed = true;
                    self.request_changed |= direction == Direction::Request;
                    let replacement = edit.replacement(&self.state);
                    self.state
                        .local
                        .record(edit.name.clone(), original, replacement);
                }
            }
        }
        changed
    }
}
