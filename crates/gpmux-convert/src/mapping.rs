//! Static field relationships, shared by the mapping tables and the reports.
use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Debug)]
pub struct Mapping {
    pub from: &'static [&'static str],
    pub to: &'static [&'static str],
    pub condition: &'static str,
    pub action: Action,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Action {
    /// Mapped, but it is unknown whether the model honors it.
    UnknownCapability(&'static str),
    Direct,
    /// Transformed without a change of meaning.
    Custom(&'static str),
    /// The target requires a value the source did not give.
    Default(&'static str),
    Lossy(&'static str),
    /// Left out because it cannot affect the result.
    Ignored(&'static str),
    Unsupported(&'static str),
    Unimplemented(&'static str),
}

impl std::fmt::Display for Mapping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, reason) = match self.action {
            Action::UnknownCapability(reason) => ("unknown capability", reason),
            Action::Direct => ("direct", self.condition),
            Action::Custom(reason) => ("custom", reason),
            Action::Default(reason) => ("default", reason),
            Action::Lossy(reason) => ("lossy", reason),
            Action::Ignored(reason) => ("ignored", reason),
            Action::Unsupported(reason) => ("unsupported", reason),
            Action::Unimplemented(reason) => ("unimplemented", reason),
        };
        write!(f, "{name} {}: {reason}", self.from.join(", "))
    }
}

/// A concrete mapping result. Only unrecognized field paths are dynamic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub field: Cow<'static, str>,
    pub action: Action,
}

impl std::fmt::Display for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {:?}", self.field, self.action)
    }
}

type Observer = Arc<dyn Fn(&Observation) + Send + Sync>;

#[derive(Clone, Default)]
pub struct Applied {
    seen: Arc<Mutex<Vec<Observation>>>,
    sink: Option<Observer>,
}

impl Applied {
    /// A stream can discover a loss long after the response headers were sent.
    pub fn observe(sink: impl Fn(&Observation) + Send + Sync + 'static) -> Self {
        Self {
            sink: Some(Arc::new(sink)),
            ..Self::default()
        }
    }
    fn record(&self, field: Cow<'static, str>, action: Action) {
        let mut rules = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let rule = Observation { field, action };
        // Unknown client field names cannot grow the trace without bound.
        if rules.len() < 128 && !rules.contains(&rule) {
            rules.push(rule.clone());
            drop(rules);
            if let Some(sink) = &self.sink {
                sink(&rule)
            }
        }
    }

    pub(crate) fn split(&self, field: &'static str, reason: &'static str) {
        self.record(field.into(), Action::Custom(reason));
    }
    pub(crate) fn loss(&self, field: &'static str, reason: &'static str) {
        self.record(field.into(), Action::Lossy(reason));
    }
    pub(crate) fn defaulted(&self, field: &'static str, reason: &'static str) {
        self.record(field.into(), Action::Default(reason));
    }
    pub(crate) fn ignored(&self, field: &'static str, reason: &'static str) {
        self.record(field.into(), Action::Ignored(reason));
    }
    pub(crate) fn unverified(&self, field: &'static str, reason: &'static str) {
        self.record(field.into(), Action::UnknownCapability(reason));
    }
    pub(crate) fn unknown(&self, field: &str) {
        self.record(
            Cow::Owned(field.chars().take(256).collect()),
            Action::Unimplemented("unknown field omitted"),
        );
    }
    pub fn take(&self) -> Vec<Observation> {
        std::mem::take(&mut self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[derive(Debug)]
pub struct ConversionError {
    pub field: String,
    pub rule: Option<&'static Mapping>,
    pub reason: String,
}

impl std::fmt::Display for ConversionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "conversion failed at {}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ConversionError {}
