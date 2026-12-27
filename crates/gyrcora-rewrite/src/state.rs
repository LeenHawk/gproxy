//! A fresh attempt owns its completed steps. Running exchanges see immutable snapshots.
use crate::{Context, Error, Rules};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

/// The caller's headers that conditions read, by field name. Taken from the call
/// itself, since a conversion does not carry them into the upstream request.
#[derive(Clone, Default)]
pub struct CallerHeaders(pub(super) Option<Arc<BTreeMap<String, Value>>>);

#[derive(Default)]
pub struct Attempt {
    caller: CallerHeaders,
    owner: Arc<()>,
    completed: Arc<BTreeMap<String, Arc<Records>>>,
}

impl Attempt {
    pub fn new(caller: CallerHeaders) -> Self {
        Self {
            caller,
            ..Self::default()
        }
    }

    pub fn caller(&self) -> &CallerHeaders {
        &self.caller
    }

    /// Parallel calls can start from the same snapshot without sharing mutable state.
    pub fn begin(&self, rules: &Rules) -> Context {
        Context::new(
            rules.clone(),
            self.caller.clone(),
            Some(Inputs {
                owner: self.owner.clone(),
                completed: self.completed.clone(),
            }),
        )
    }

    /// The engine publishes only a successful, fully consumed exchange.
    /// An abandoned branch is simply dropped. Reusing a step name would be ambiguous.
    pub fn publish(&mut self, step: &str, context: Context) -> Result<(), Error> {
        use std::collections::btree_map::Entry;
        let error = |reason| Error {
            rule: step.into(),
            reason,
        };
        let State { inputs, local, .. } = context.state;
        if !inputs.is_some_and(|i| Arc::ptr_eq(&i.owner, &self.owner)) {
            return Err(error("exchange belongs to a different attempt"));
        }
        if !identifier(step) {
            return Err(error("invalid step name"));
        }
        match Arc::make_mut(&mut self.completed).entry(step.to_owned()) {
            Entry::Vacant(slot) => {
                slot.insert(Arc::new(local));
                Ok(())
            }
            Entry::Occupied(_) => Err(error("duplicate step name")),
        }
    }
}

pub(crate) fn identifier(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) struct Inputs {
    owner: Arc<()>,
    completed: Arc<BTreeMap<String, Arc<Records>>>,
}

#[derive(Default)]
pub(super) struct Records {
    pub changes: Vec<Arc<str>>,
    pub values: BTreeMap<Arc<str>, Record>,
}

impl Records {
    /// Record the first real change once, even when a stream repeats the field.
    pub fn record(
        &mut self,
        name: Arc<str>,
        original: Option<Value>,
        replacement: Option<Arc<Value>>,
    ) {
        if let std::collections::btree_map::Entry::Vacant(slot) = self.values.entry(name) {
            self.changes.push(slot.key().clone());
            slot.insert(Record::Changed {
                original,
                replacement,
            });
        }
    }

    pub fn capture(&mut self, name: Arc<str>, value: Value) {
        self.values.insert(name, Record::Captured(Arc::new(value)));
    }
}

pub(super) enum Record {
    Captured(Arc<Value>),
    Changed {
        original: Option<Value>,
        replacement: Option<Arc<Value>>,
    },
}

#[derive(Default)]
pub(super) struct State {
    pub local: Records,
    pub inputs: Option<Inputs>,
    pub caller: CallerHeaders,
    /// Values of earlier parts and facts retained for a stream, by field name.
    pub known: BTreeMap<String, Value>,
    /// The head of the reply was seen, so its values are final.
    pub replied: bool,
}

impl State {
    pub fn kept(&self, field: &str) -> Option<&Value> {
        let caller = || self.caller.0.as_ref()?.get(field);
        self.known.get(field).or_else(caller)
    }

    pub fn get(&self, key: &str) -> Option<&Record> {
        match key.split_once('.') {
            Some((step, name)) => self.inputs.as_ref()?.completed.get(step)?.values.get(name),
            None => self.local.values.get(key),
        }
    }

    pub fn changed(&self, key: &str) -> bool {
        matches!(self.get(key), Some(Record::Changed { .. }))
    }

    pub fn inverse(&self, key: &str) -> Option<(&Value, &Value)> {
        match self.get(key)? {
            Record::Changed {
                original: Some(old),
                replacement: Some(new),
            } => Some((new, old)),
            _ => None,
        }
    }

    pub fn original(&self, key: &str) -> Option<&Value> {
        match self.get(key)? {
            Record::Changed { original, .. } => original.as_ref(),
            _ => None,
        }
    }

    pub fn variable(&self, key: &str) -> Option<&Arc<Value>> {
        match self.get(key)? {
            Record::Captured(value) => Some(value),
            _ => None,
        }
    }
}
