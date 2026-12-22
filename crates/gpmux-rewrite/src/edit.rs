use crate::{Action, Direction, Edit, Expression, Facts, Target, Unit, state::State};
use http::{HeaderMap, HeaderName, HeaderValue, header::Entry};
use serde_json::Value;
use std::sync::Arc;

type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Compiled {
    pub direction: Direction,
    pub when: Option<Expression>,
    operation: Operation,
    pub name: Arc<str>,
    replacement: Option<Arc<Value>>,
}

enum Operation {
    Json(Path, Change<Value>),
    Capture(Path),
    SetFrom(Path, String),
    Restore(Path, String),
    Header(HeaderName, Change<HeaderValue>),
    RestoreHeader(HeaderName, String),
    Query(String, Change<String>),
}

enum Change<T> {
    Set(T),
    Replace(T, T),
    Remove,
}

impl Action {
    fn compile<T>(self, parse: impl Fn(Value) -> Result<T>) -> Result<Change<T>> {
        Ok(match self {
            Self::Set(value) => Change::Set(parse(value)?),
            Self::Replace { from, to } => Change::Replace(parse(from)?, parse(to)?),
            Self::Remove => Change::Remove,
            Self::Restore(_) | Self::Capture | Self::SetFrom(_) => {
                return Err("unsupported action for this target");
            }
        })
    }
}

struct Path {
    event: Option<String>,
    keys: Vec<String>,
}

impl Edit {
    pub(super) fn compile(self, direction: Direction, name: Arc<str>) -> Result<Compiled> {
        self.validate_when(direction)?;
        let replacement = match &self.action {
            Action::Set(_) if matches!(&self.target, Target::Json { path, .. } if path.split('.').any(|s| s == "*")) => {
                None
            }
            Action::Set(to) | Action::Replace { to, .. } => Some(Arc::new(to.clone())),
            _ => None,
        };
        let operation = match self.target {
            Target::Json { path, event } => {
                let keys: Vec<_> = path.split('.').map(str::to_owned).collect();
                if keys.len() > 128 || keys.iter().any(String::is_empty) {
                    return Err("invalid JSON path");
                }
                let path = Path { keys, event };
                match self.action {
                    Action::Capture if path.keys.iter().any(|s| s == "*") => {
                        return Err("capture needs a single JSON value");
                    }
                    Action::Capture => Operation::Capture(path),
                    Action::SetFrom(key) => Operation::SetFrom(path, key),
                    Action::Restore(key) => Operation::Restore(path, key),
                    action => Operation::Json(path, action.compile(Ok)?),
                }
            }
            Target::Header(name) => {
                let name =
                    HeaderName::from_bytes(name.as_bytes()).map_err(|_| "invalid header name")?;
                match self.action {
                    Action::Restore(key) => Operation::RestoreHeader(name, key),
                    action => Operation::Header(
                        name,
                        action.compile(|v| {
                            HeaderValue::from_str(v.as_str().ok_or("expected a header string")?)
                                .map_err(|_| "invalid header value")
                        })?,
                    ),
                }
            }
            Target::Query(name) => {
                if direction == Direction::Response || name.is_empty() {
                    return Err("expected a named request parameter");
                }
                Operation::Query(
                    name,
                    self.action.compile(|v| match v {
                        Value::String(text) => Ok(text),
                        _ => Err("query values must be strings"),
                    })?,
                )
            }
        };
        Ok(Compiled {
            name,
            direction,
            when: self.when,
            operation,
            replacement,
        })
    }
}

impl Compiled {
    pub fn replacement(&self, state: &State) -> Option<Arc<Value>> {
        match &self.operation {
            Operation::SetFrom(_, key) => state.variable(key).cloned(),
            _ => self.replacement.clone(),
        }
    }

    pub fn is_json(&self) -> bool {
        !matches!(
            self.operation,
            Operation::Header(..) | Operation::RestoreHeader(..) | Operation::Query(..)
        )
    }

    pub fn run(
        &self,
        unit: &mut Unit<'_>,
        facts: &Facts<'_>,
        changed: bool,
        state: &State,
        capture: &mut Option<Value>,
    ) -> bool {
        let matches = |body: Option<&Value>, event: Option<&str>| {
            self.matches(body, event, facts, changed, state)
        };
        match (&self.operation, unit) {
            (Operation::Json(path, action), Unit::Json { value, event })
                if path.accepts(*event) && matches(Some(value), *event) =>
            {
                json(value, &path.keys, &action.borrow(), capture)
            }
            (Operation::Capture(path), Unit::Json { value, event })
                if path.accepts(*event) && matches(Some(value), *event) =>
            {
                *capture = path.read(value).cloned();
                false
            }
            (Operation::SetFrom(path, key), Unit::Json { value, event })
                if path.accepts(*event) && matches(Some(value), *event) =>
            {
                state
                    .variable(key)
                    .is_some_and(|v| json(value, &path.keys, &Change::Set(v), capture))
            }
            (Operation::Restore(path, key), Unit::Json { value, event })
                if path.accepts(*event) && matches(Some(value), *event) =>
            {
                state.inverse(key).is_some_and(|(from, to)| {
                    json(value, &path.keys, &Change::Replace(from, to), capture)
                })
            }
            (Operation::RestoreHeader(name, key), Unit::Headers(headers))
                if matches(None, None) =>
            {
                let Some((from, to)) = state.inverse(key) else {
                    return false;
                };
                let (Some(from), Some(to)) = (from.as_str(), to.as_str()) else {
                    return false;
                };
                let Ok(to) = HeaderValue::from_str(to) else {
                    return false;
                };
                replace_header(headers, name, from.as_bytes(), &to)
            }
            (Operation::Header(name, action), Unit::Headers(headers)) if matches(None, None) => {
                let applied = header(headers, name, action);
                if applied && let Change::Replace(from, _) = action {
                    *capture = from.to_str().ok().map(Value::from);
                }
                applied
            }
            (Operation::Query(name, action), Unit::Query(query)) if matches(None, None) => {
                let applied = parameter(query, name, action);
                if applied && let Change::Replace(from, _) = action {
                    *capture = Some(Value::from(from.as_str()));
                }
                applied
            }
            _ => false,
        }
    }
}

impl Path {
    fn read<'a>(&self, mut value: &'a Value) -> Option<&'a Value> {
        for key in &self.keys {
            value = match value {
                Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
                Value::Object(map) => map.get(key)?,
                _ => return None,
            };
        }
        Some(value)
    }

    fn accepts(&self, event: Option<&str>) -> bool {
        self.event.as_deref().is_none_or(|e| Some(e) == event)
    }
}

impl<T> Change<T> {
    fn borrow(&self) -> Change<&T> {
        match self {
            Self::Set(v) => Change::Set(v),
            Self::Replace(from, to) => Change::Replace(from, to),
            Self::Remove => Change::Remove,
        }
    }
}

fn json(
    value: &mut Value,
    path: &[String],
    action: &Change<&Value>,
    capture: &mut Option<Value>,
) -> bool {
    let Some((key, tail)) = path.split_first() else {
        let next = match *action {
            Change::Set(next) => next,
            Change::Replace(from, next) if from == value => next,
            _ => return false,
        };
        if next == value {
            return false;
        }
        *capture = Some(std::mem::replace(value, next.clone()));
        return true;
    };
    let remove = tail.is_empty() && matches!(action, Change::Remove);
    let mut visit = |child: &mut Value| json(child, tail, action, capture);
    match value {
        Value::Object(map) if key == "*" => {
            let mut changed = false;
            map.retain(|_, v| {
                changed |= remove || visit(v);
                !remove
            });
            changed
        }
        Value::Array(items) if key == "*" => {
            let mut changed = false;
            items.retain_mut(|v| {
                changed |= remove || visit(v);
                !remove
            });
            changed
        }
        Value::Object(map) => {
            if remove {
                *capture = map.remove(key);
                return capture.is_some();
            }
            if let Some(child) = map.get_mut(key) {
                return visit(child);
            }
            if tail.is_empty()
                && let Change::Set(next) = *action
            {
                map.insert(key.clone(), next.clone());
                return true;
            }
            false
        }
        Value::Array(items) => {
            let Ok(index) = key.parse::<usize>() else {
                return false;
            };
            if remove && index < items.len() {
                *capture = Some(items.remove(index));
                return true;
            }
            items.get_mut(index).is_some_and(visit)
        }
        _ => false,
    }
}

fn header(headers: &mut HeaderMap, name: &HeaderName, action: &Change<HeaderValue>) -> bool {
    match action {
        Change::Set(next) => {
            if headers.get_all(name).iter().eq([next]) {
                return false;
            }
            headers.insert(name.clone(), next.clone());
            true
        }
        Change::Remove => headers.remove(name).is_some(),
        Change::Replace(from, to) => replace_header(headers, name, from.as_bytes(), to),
    }
}

fn replace_header(
    headers: &mut HeaderMap,
    name: &HeaderName,
    from: &[u8],
    to: &HeaderValue,
) -> bool {
    let Entry::Occupied(mut entry) = headers.entry(name) else {
        return false;
    };
    let mut changed = false;
    for value in entry.iter_mut() {
        if value.as_bytes() == from && value != to {
            *value = to.clone();
            changed = true;
        }
    }
    changed
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Allocate output only on the first changed parameter.
fn parameter(query: &mut Option<String>, name: &str, action: &Change<String>) -> bool {
    let raw = query.as_deref().unwrap_or_default();
    let mut output = None;
    let mut found = false;
    let mut offset = 0;
    for part in raw.split('&') {
        let pair = form_urlencoded::parse(part.as_bytes())
            .next()
            .filter(|(key, _)| key == name);
        let mut replacement = None;
        let mut remove = false;
        if let Some((_, value)) = pair {
            found = true;
            match action {
                Change::Remove => remove = true,
                Change::Set(to) if value != *to => replacement = Some(to),
                Change::Replace(from, to) if value == *from && from != to => replacement = Some(to),
                _ => {}
            }
        }
        if remove || replacement.is_some() {
            output.get_or_insert_with(|| raw[..offset].to_owned());
        }
        if let Some(out) = &mut output
            && !remove
        {
            if let Some(text) = replacement {
                out.push_str(part.split('=').next().unwrap_or_default());
                out.push('=');
                out.push_str(&encode(text));
            } else {
                out.push_str(part);
            }
            out.push('&');
        }
        offset += part.len() + 1;
    }
    if !found && let Change::Set(text) = action {
        let join = if raw.is_empty() { "" } else { "&" };
        *query = Some(format!("{raw}{join}{}={}", encode(name), encode(text)));
        return true;
    }
    if let Some(mut out) = output {
        out.pop();
        *query = (!out.is_empty()).then_some(out);
        return true;
    }
    false
}
