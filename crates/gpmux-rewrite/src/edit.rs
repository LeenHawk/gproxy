use super::{Action, Edit, Error, Rule, Target, Unit};
use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

type Result<T> = std::result::Result<T, &'static str>;

impl Rule {
    pub(crate) fn error(&self, reason: &'static str) -> Error {
        Error {
            rule: self.name.clone(),
            reason,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.request.is_none() && self.response.is_none() {
            return Err("expected a request or response edit");
        }
        for edit in self.request.iter().chain(&self.response) {
            match &edit.target {
                Target::Json { path, .. } => {
                    if path.split('.').any(str::is_empty) || path.split('.').count() > 128 {
                        return Err("invalid JSON path");
                    }
                }
                Target::Header(name) => {
                    header_name(name)?;
                    for value in edit.action.values() {
                        header_value(value)?;
                    }
                }
                Target::Query(name) => {
                    if name.is_empty() {
                        return Err("empty query name");
                    }
                    if edit.action.values().any(|v| !v.is_string()) {
                        return Err("query values must be strings");
                    }
                }
            }
        }
        if self
            .request
            .as_ref()
            .is_some_and(|e| matches!(e.action, Action::Restore))
        {
            return Err("restore is a response action");
        }
        if let Some(response) = &self.response {
            if matches!(response.target, Target::Query(_)) {
                return Err("responses have no query");
            }
            if matches!(response.action, Action::Restore) {
                match &self.request {
                    Some(Edit {
                        action: Action::Replace { from, to },
                        ..
                    }) => {
                        if matches!(response.target, Target::Header(_)) {
                            header_value(from)?;
                            header_value(to)?;
                        }
                    }
                    Some(Edit {
                        action: Action::Set(_),
                        target: Target::Json { path, .. },
                        ..
                    }) if !path.split('.').any(|s| s == "*")
                        && matches!(response.target, Target::Json { .. }) => {}
                    _ => return Err("restore requires replace or a single JSON field set"),
                }
            }
        }
        Ok(())
    }
}

impl Edit {
    /// Capture only the selected value, before a linked Set overwrites it.
    pub(crate) fn original(&self, unit: &Unit<'_>) -> Option<Value> {
        let (Target::Json { path, .. }, Unit::Json { value, .. }) = (&self.target, unit) else {
            return None;
        };
        let mut current = &**value;
        for key in path.split('.') {
            current = match current {
                Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
                Value::Object(map) => map.get(key)?,
                _ => return None,
            };
        }
        Some(current.clone())
    }

    pub(crate) fn apply(&self, unit: &mut Unit<'_>, action: &Action) -> Result<bool> {
        match (&self.target, unit) {
            (
                Target::Json { path, event },
                Unit::Json {
                    value,
                    event: current,
                },
            ) if event.is_none() || event.as_deref() == *current => {
                Ok(json(value, &path.split('.').collect::<Vec<_>>(), action))
            }
            (Target::Header(name), Unit::Headers(headers)) => {
                header(headers, header_name(name)?, action)
            }
            (Target::Query(name), Unit::Query(query)) => Ok(parameter(query, name, action)),
            _ => Ok(false),
        }
    }
}

impl Action {
    fn values(&self) -> impl Iterator<Item = &Value> {
        match self {
            Self::Set(value) => [Some(value), None],
            Self::Replace { from, to } => [Some(from), Some(to)],
            _ => [None, None],
        }
        .into_iter()
        .flatten()
    }

    fn replacement(&self, current: &Value) -> Option<&Value> {
        match self {
            Self::Set(value) if value != current => Some(value),
            Self::Replace { from, to } if from == current && from != to => Some(to),
            _ => None,
        }
    }
}

/// Set may add a final key. Missing parents are never synthesized.
fn json(value: &mut Value, path: &[&str], action: &Action) -> bool {
    let Some((&key, tail)) = path.split_first() else {
        if let Some(next) = action.replacement(value) {
            *value = next.clone();
            return true;
        }
        return false;
    };
    let remove = tail.is_empty() && matches!(action, Action::Remove);
    match value {
        Value::Object(map) if key == "*" => {
            if remove {
                let changed = !map.is_empty();
                map.clear();
                return changed;
            }
            let mut changed = false;
            for child in map.values_mut() {
                changed |= json(child, tail, action);
            }
            changed
        }
        Value::Object(map) => {
            if remove {
                return map.remove(key).is_some();
            }
            if let Some(child) = map.get_mut(key) {
                return json(child, tail, action);
            }
            if tail.is_empty()
                && let Action::Set(next) = action
            {
                map.insert(key.to_owned(), next.clone());
                return true;
            }
            false
        }
        Value::Array(items) if key == "*" => {
            if remove {
                let changed = !items.is_empty();
                items.clear();
                return changed;
            }
            let mut changed = false;
            for child in items {
                changed |= json(child, tail, action);
            }
            changed
        }
        Value::Array(items) => {
            let Ok(index) = key.parse::<usize>() else {
                return false;
            };
            if remove && index < items.len() {
                items.remove(index);
                return true;
            }
            items.get_mut(index).is_some_and(|v| json(v, tail, action))
        }
        _ => false,
    }
}

fn header_name(name: &str) -> Result<HeaderName> {
    HeaderName::from_bytes(name.as_bytes()).map_err(|_| "invalid header name")
}

fn header_value(value: &Value) -> Result<HeaderValue> {
    HeaderValue::from_str(value.as_str().ok_or("header values must be strings")?)
        .map_err(|_| "invalid header value")
}

fn header(headers: &mut HeaderMap, name: HeaderName, action: &Action) -> Result<bool> {
    match action {
        Action::Set(value) => {
            let next = header_value(value)?;
            if headers.get_all(&name).iter().eq([&next]) {
                return Ok(false);
            }
            headers.insert(name, next);
            Ok(true)
        }
        Action::Remove => Ok(headers.remove(name).is_some()),
        Action::Replace { from, to } => {
            let (from, to) = (header_value(from)?, header_value(to)?);
            let mut changed = false;
            for (key, value) in headers.iter_mut() {
                if key == name && *value == from && from != to {
                    *value = to.clone();
                    changed = true;
                }
            }
            Ok(changed)
        }
        Action::Restore => Err("unresolved response action"),
    }
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Keep repeated keys, order and the raw encoding of untouched segments.
fn parameter(query: &mut Option<String>, name: &str, action: &Action) -> bool {
    let mut parts = Vec::new();
    let mut found = false;
    let mut changed = false;
    for raw in query
        .as_deref()
        .filter(|q| !q.is_empty())
        .into_iter()
        .flat_map(|q| q.split('&'))
    {
        if let Some((key, value)) = form_urlencoded::parse(raw.as_bytes()).next()
            && key == name
        {
            found = true;
            if matches!(action, Action::Remove) {
                changed = true;
                continue;
            }
            if let Some(next) = action.replacement(&Value::String(value.into_owned()))
                && let Some(text) = next.as_str()
            {
                parts.push(format!(
                    "{}={}",
                    raw.split('=').next().unwrap_or_default(),
                    encode(text)
                ));
                changed = true;
                continue;
            }
        }
        parts.push(raw.to_owned());
    }
    if !found && let Action::Set(Value::String(text)) = action {
        parts.push(format!("{}={}", encode(name), encode(text)));
        changed = true;
    }
    if changed {
        *query = (!parts.is_empty()).then(|| parts.join("&"));
    }
    changed
}
