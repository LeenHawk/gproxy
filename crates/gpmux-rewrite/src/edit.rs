use crate::{
    Action, CacheBreakpoint, Direction, Edit, Expression, Facts, SystemText, Target, Unit,
    condition::Read, prompt, state::State,
};
use fancy_regex::Regex;
use http::{HeaderMap, HeaderName, HeaderValue, header::Entry};
use serde_json::Value;
use std::{borrow::Cow, sync::Arc};

type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Compiled {
    pub direction: Direction,
    pub when: Option<Expression>,
    pub filter: Option<jmespath::Expression<'static>>,
    pub reads: Vec<Read>,
    operations: Vec<Operation>,
    pub name: Arc<str>,
    replacement: Option<Arc<Value>>,
}

enum Operation {
    Json(Path, JsonAction),
    Body(BodyAction),
    Header(HeaderName, HeaderAction),
    Query(String, Change<String>),
}

enum JsonAction {
    Edit(Change<Value>),
    Capture,
    SetFrom(String),
    Restore(String),
}

enum BodyAction {
    Match(Matcher),
    Patch(json_patch::Patch),
    SystemText(SystemText),
    CacheBreakpoint(CacheBreakpoint),
}

enum HeaderAction {
    Edit(Change<HeaderValue>),
    Restore(String),
}

pub(super) enum Effect {
    Unchanged,
    Captured(Value),
    Changed { original: Option<Value> },
}

impl Effect {
    fn changed(applied: bool) -> Self {
        if applied {
            Self::Changed { original: None }
        } else {
            Self::Unchanged
        }
    }
}

enum Change<T> {
    Set(T),
    Replace(T, T),
    Match(Arc<Matcher>),
    Merge(T),
    Insert(T),
    Remove,
}

struct Matcher {
    pattern: Regex,
    with: String,
}

impl Matcher {
    fn new(pattern: &str, with: String) -> Result<Self> {
        let pattern = Regex::new(pattern).map_err(|_| "invalid pattern")?;
        Ok(Self { pattern, with })
    }

    /// None if the text stays the same. A pattern that gives up matches nothing.
    fn replace(&self, text: &str) -> Option<String> {
        match self.pattern.try_replacen(text, 0, self.with.as_str()) {
            Ok(Cow::Owned(next)) if next != text => Some(next),
            _ => None,
        }
    }
}

impl Action {
    fn compile<T>(self, parse: impl Fn(Value) -> Result<T>) -> Result<Change<T>> {
        Ok(match self {
            Self::Set(value) => Change::Set(parse(value)?),
            Self::Replace { from, to } => Change::Replace(parse(from)?, parse(to)?),
            Self::ReplaceMatch { pattern, with } => {
                Change::Match(Arc::new(Matcher::new(&pattern, with)?))
            }
            Self::Merge(value) => Change::Merge(parse(value)?),
            Self::Insert(value) => Change::Insert(parse(value)?),
            Self::Remove => Change::Remove,
            Self::Restore(_)
            | Self::Capture
            | Self::SetFrom(_)
            | Self::JsonPatch(_)
            | Self::SystemText(_)
            | Self::CacheBreakpoint(_) => {
                return Err("unsupported action for this target");
            }
        })
    }
}

struct Path {
    event: Option<String>,
    keys: Vec<String>,
    /// Setting a field of a request adds the objects around it. A reply is many
    /// different records, which must not all get them.
    create: bool,
}

impl Edit {
    pub(super) fn compile(self, direction: Direction, name: Arc<str>) -> Result<Compiled> {
        let reads = self.validate_when(direction)?;
        let filter = self
            .body
            .as_deref()
            .map(jmespath::compile)
            .transpose()
            .map_err(|_| "invalid body filter")?;
        let Some(first) = self.targets.first() else {
            return Err("expected a target");
        };
        let kind = std::mem::discriminant(first);
        if self
            .targets
            .iter()
            .any(|t| std::mem::discriminant(t) != kind)
        {
            return Err("the targets must be of one kind");
        }
        let many = self.targets.len() > 1;
        if many && self.action == Action::Capture {
            return Err("capture needs a single JSON value");
        }
        let wildcard =
            matches!(first, Target::Json { path, .. } if path.split('.').any(|s| s == "*"));
        let replacement = match &self.action {
            Action::Set(_) if many || wildcard => None,
            Action::Set(to) | Action::Replace { to, .. } => Some(Arc::new(to.clone())),
            _ => None,
        };
        let action = self.action;
        let operations = self
            .targets
            .into_iter()
            .map(|target| target.compile(direction, action.clone()))
            .collect::<Result<_>>()?;
        Ok(Compiled {
            name,
            direction,
            when: self.when,
            filter,
            reads,
            operations,
            replacement,
        })
    }
}

impl Target {
    fn compile(self, direction: Direction, action: Action) -> Result<Operation> {
        let index = |path: &str| {
            path.rsplit('.')
                .next()
                .is_some_and(|key| key.parse::<usize>().is_ok())
        };
        if matches!(action, Action::Insert(_))
            && !matches!(&self, Self::Json { path, .. } if index(path))
        {
            return Err("inserting needs a JSON path that ends with a list position");
        }
        Ok(match self {
            Target::Json { path, event } => {
                let keys: Vec<_> = path.split('.').map(str::to_owned).collect();
                if keys.len() > 128 || keys.iter().any(String::is_empty) {
                    return Err("invalid JSON path");
                }
                let action = match action {
                    Action::Capture if keys.iter().any(|s| s == "*") => {
                        return Err("capture needs a single JSON value");
                    }
                    Action::Capture => JsonAction::Capture,
                    Action::SetFrom(key) => JsonAction::SetFrom(key),
                    Action::Restore(key) => JsonAction::Restore(key),
                    Action::Merge(value) if !value.is_object() => {
                        return Err("only an object can be merged");
                    }
                    action => JsonAction::Edit(action.compile(Ok)?),
                };
                let path = Path {
                    keys,
                    event,
                    create: direction == Direction::Request,
                };
                Operation::Json(path, action)
            }
            Target::Body => Operation::Body(match action {
                Action::ReplaceMatch { pattern, with } => {
                    BodyAction::Match(Matcher::new(&pattern, with)?)
                }
                Action::JsonPatch(steps) => BodyAction::Patch(
                    serde_json::from_value(steps).map_err(|_| "invalid JSON Patch")?,
                ),
                Action::SystemText(_) | Action::CacheBreakpoint(_)
                    if direction == Direction::Response =>
                {
                    return Err("only requests have a prompt");
                }
                Action::SystemText(edit) if edit.text.is_empty() => {
                    return Err("expected a text");
                }
                Action::SystemText(edit) => BodyAction::SystemText(edit),
                Action::CacheBreakpoint(edit) if !edit.is_valid() => {
                    return Err("invalid index or lifetime of the cache breakpoint");
                }
                Action::CacheBreakpoint(edit) => BodyAction::CacheBreakpoint(edit),
                _ => return Err("unsupported action for this target"),
            }),
            Target::Header(name) => {
                let name =
                    HeaderName::from_bytes(name.as_bytes()).map_err(|_| "invalid header name")?;
                let action = match action {
                    Action::Restore(key) => HeaderAction::Restore(key),
                    action => HeaderAction::Edit(action.compile(|v| {
                        HeaderValue::from_str(v.as_str().ok_or("expected a header string")?)
                            .map_err(|_| "invalid header value")
                    })?),
                };
                Operation::Header(name, action)
            }
            Target::Query(name) => {
                if direction == Direction::Response || name.is_empty() {
                    return Err("expected a named request parameter");
                }
                Operation::Query(
                    name,
                    action.compile(|v| match v {
                        Value::String(text) => Ok(text),
                        _ => Err("query values must be strings"),
                    })?,
                )
            }
        })
    }
}

impl Compiled {
    pub fn replacement(&self, state: &State) -> Option<Arc<Value>> {
        match self.operations.as_slice() {
            [Operation::Json(_, JsonAction::SetFrom(key))] => state.variable(key).cloned(),
            _ => self.replacement.clone(),
        }
    }

    pub fn is_json(&self) -> bool {
        matches!(
            self.operations.first(),
            Some(Operation::Json(..) | Operation::Body(_))
        )
    }

    pub fn is_text(&self) -> bool {
        matches!(
            self.operations.first(),
            Some(Operation::Body(BodyAction::Match(_)))
        )
    }

    /// The condition is judged once. Every target then sees the edits before it.
    pub fn run(
        &self,
        unit: &mut Unit<'_>,
        seen: &mut Option<jmespath::Rcvar>,
        facts: &Facts<'_>,
        changed: bool,
        state: &State,
    ) -> Effect {
        let (body, event) = match &*unit {
            Unit::Json { value, event, .. } => (Some(&**value), *event),
            _ => (None, None),
        };
        if !self.operations.iter().any(|item| item.accepts(unit))
            || !self.matches(body, event, facts, changed, state)
            || !self.filtered(body, seen)
        {
            return Effect::Unchanged;
        }
        let mut result = Effect::Unchanged;
        for operation in &self.operations {
            if !operation.accepts(unit) {
                continue;
            }
            let effect = operation.run(unit, facts, state);
            if matches!(result, Effect::Unchanged) {
                result = effect;
            }
        }
        if matches!(result, Effect::Changed { .. }) {
            *seen = None;
        }
        result
    }
}

impl Operation {
    fn accepts(&self, unit: &Unit<'_>) -> bool {
        match (self, unit) {
            (Self::Json(path, _), Unit::Json { event, .. }) => path.accepts(*event),
            (Self::Header(..), Unit::Headers(_))
            | (Self::Query(..), Unit::Query(_))
            | (Self::Body(_), Unit::Json { .. })
            | (Self::Body(BodyAction::Match(_)), Unit::Text(_)) => true,
            _ => false,
        }
    }

    fn run(&self, unit: &mut Unit<'_>, facts: &Facts<'_>, state: &State) -> Effect {
        match (self, unit) {
            (Self::Json(path, action), Unit::Json { value, text, .. }) => {
                let effect = action.run(value, path, state);
                if matches!(effect, Effect::Changed { .. }) {
                    *text = None;
                }
                effect
            }
            (Self::Body(BodyAction::Match(matcher)), Unit::Json { value, text, .. }) => {
                let next = match text {
                    Some(text) => matcher.replace(text),
                    None => matcher.replace(&value.to_string()),
                };
                let Some((next, edited)) =
                    next.and_then(|next| Some((serde_json::from_str(&next).ok()?, next)))
                else {
                    return Effect::Unchanged;
                };
                **value = next;
                *text = Some(edited.into());
                Effect::changed(true)
            }
            (Self::Body(BodyAction::Match(matcher)), Unit::Text(text)) => {
                let next = matcher.replace(text);
                let changed = next.is_some();
                if let Some(next) = next {
                    **text = next;
                }
                Effect::changed(changed)
            }
            (Self::Body(action), Unit::Json { value, event, text }) => {
                let changed = action.run(value, *event, facts);
                if changed {
                    *text = None;
                }
                Effect::changed(changed)
            }
            (Self::Header(name, action), Unit::Headers(headers)) => {
                action.run(headers, name, state)
            }
            (Self::Query(name, action), Unit::Query(query)) => {
                if !parameter(query, name, action) {
                    return Effect::Unchanged;
                }
                Effect::Changed {
                    original: action.replaced().map(|from| from.as_str().into()),
                }
            }
            _ => Effect::Unchanged,
        }
    }
}

impl BodyAction {
    /// An edit that does not fit leaves the record as it was.
    fn run(&self, value: &mut Value, event: Option<&str>, facts: &Facts<'_>) -> bool {
        let mut next = value.clone();
        let applied = match self {
            Self::Match(_) => false,
            Self::Patch(steps) => json_patch::patch_unsafe(&mut next, steps).is_ok(),
            // The other messages of a Responses connection have no prompt.
            _ if event.is_some_and(|event| event != "response.create") => false,
            Self::SystemText(edit) => prompt::system_text(&mut next, facts.dialect, edit),
            Self::CacheBreakpoint(edit) => prompt::cache_breakpoint(&mut next, facts.dialect, edit),
        };
        let changed = applied && next != *value;
        if changed {
            *value = next;
        }
        changed
    }
}

impl JsonAction {
    fn run(&self, value: &mut Value, path: &Path, state: &State) -> Effect {
        let keys = &path.keys;
        let change = match self {
            Self::Edit(change) => Some(change.borrow()),
            Self::Capture => {
                return lookup(value, keys.iter().map(String::as_str))
                    .map_or(Effect::Unchanged, |v| Effect::Captured(v.clone()));
            }
            Self::SetFrom(key) => state.variable(key).map(|v| Change::Set(v.as_ref())),
            Self::Restore(key) => state
                .inverse(key)
                .map(|(from, to)| Change::Replace(from, to)),
        };
        change.map_or(Effect::Unchanged, |change| {
            json(value, keys, &change, path.create)
        })
    }
}

impl HeaderAction {
    fn run(&self, headers: &mut HeaderMap, name: &HeaderName, state: &State) -> Effect {
        match self {
            Self::Edit(change) => {
                if !header(headers, name, change) {
                    return Effect::Unchanged;
                }
                Effect::Changed {
                    original: change
                        .replaced()
                        .and_then(|from| from.to_str().ok())
                        .map(Value::from),
                }
            }
            Self::Restore(key) => {
                let Some((Value::String(from), Value::String(to))) = state.inverse(key) else {
                    return Effect::Unchanged;
                };
                let Ok(to) = HeaderValue::from_str(to) else {
                    return Effect::Unchanged;
                };
                Effect::changed(replace_header(headers, name, from.as_bytes(), &to))
            }
        }
    }
}

pub(super) fn lookup<'a, 'k>(
    mut value: &'a Value,
    keys: impl IntoIterator<Item = &'k str>,
) -> Option<&'a Value> {
    for key in keys {
        value = match value {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            Value::Object(map) => map.get(key)?,
            _ => return None,
        };
    }
    Some(value)
}

impl Path {
    fn accepts(&self, event: Option<&str>) -> bool {
        self.event.as_deref().is_none_or(|e| Some(e) == event)
    }
}

impl<T> Change<T> {
    fn borrow(&self) -> Change<&T> {
        match self {
            Self::Set(v) => Change::Set(v),
            Self::Replace(from, to) => Change::Replace(from, to),
            Self::Match(matcher) => Change::Match(matcher.clone()),
            Self::Merge(v) => Change::Merge(v),
            Self::Insert(v) => Change::Insert(v),
            Self::Remove => Change::Remove,
        }
    }

    fn replaced(&self) -> Option<&T> {
        match self {
            Self::Replace(from, _) => Some(from),
            _ => None,
        }
    }
}

fn json(value: &mut Value, path: &[String], action: &Change<&Value>, create: bool) -> Effect {
    if create
        && value.is_null()
        && (!path.is_empty() || matches!(action, Change::Merge(_)))
        && let Some(next) = created(path, action)
    {
        *value = next;
        return Effect::changed(true);
    }
    let Some((key, tail)) = path.split_first() else {
        let next = match action {
            Change::Merge(fields) => return Effect::changed(merge(value, fields)),
            Change::Set(next) if *next != value => (*next).clone(),
            Change::Replace(from, next) if *from == value && *next != value => (*next).clone(),
            Change::Match(matcher) => match value.as_str().and_then(|text| matcher.replace(text)) {
                Some(next) => next.into(),
                None => return Effect::Unchanged,
            },
            _ => return Effect::Unchanged,
        };
        return Effect::Changed {
            original: Some(std::mem::replace(value, next)),
        };
    };
    let remove = tail.is_empty() && matches!(action, Change::Remove);
    if key == "*" {
        return each(value, remove, |child| json(child, tail, action, create));
    }
    match value {
        Value::Object(map) => {
            if remove {
                return map
                    .remove(key)
                    .map_or(Effect::Unchanged, |old| Effect::Changed {
                        original: Some(old),
                    });
            }
            if let Some(child) = map.get_mut(key) {
                return json(child, tail, action, create);
            }
            if (create || tail.is_empty() && matches!(action, Change::Set(_)))
                && let Some(next) = created(tail, action)
            {
                map.insert(key.clone(), next);
                return Effect::changed(true);
            }
            Effect::Unchanged
        }
        Value::Array(items) => {
            if tail.is_empty()
                && let Change::Insert(next) = *action
            {
                let Some(index) = key.parse().ok().filter(|&i| i <= items.len()) else {
                    return Effect::Unchanged;
                };
                items.insert(index, next.clone());
                return Effect::changed(true);
            }
            let index = key.parse::<usize>().ok();
            if create
                && index == Some(items.len())
                && let Some(next) = created(tail, action)
            {
                items.push(next);
                return Effect::changed(true);
            }
            let Some(index) = index.filter(|&i| i < items.len()) else {
                return Effect::Unchanged;
            };
            if remove {
                return Effect::Changed {
                    original: Some(items.remove(index)),
                };
            }
            json(&mut items[index], tail, action, create)
        }
        _ => Effect::Unchanged,
    }
}

/// The value to put where the path leads to nothing yet.
fn created(path: &[String], action: &Change<&Value>) -> Option<Value> {
    let (Change::Set(next) | Change::Merge(next)) = *action else {
        return None;
    };
    let named = |key: &String| key != "*" && key.parse::<usize>().is_err();
    path.iter().all(named).then(|| {
        path.iter().rev().fold(next.clone(), |value, key| {
            Value::Object([(key.clone(), value)].into_iter().collect())
        })
    })
}

fn merge(value: &mut Value, fields: &Value) -> bool {
    let (Some(value), Some(fields)) = (value.as_object_mut(), fields.as_object()) else {
        return false;
    };
    let mut changed = false;
    for (key, field) in fields {
        match value.get_mut(key) {
            Some(old) if old == field => {}
            Some(old) if old.is_object() && field.is_object() => changed |= merge(old, field),
            _ => {
                value.insert(key.clone(), field.clone());
                changed = true;
            }
        }
    }
    changed
}

fn each(value: &mut Value, remove: bool, mut visit: impl FnMut(&mut Value) -> Effect) -> Effect {
    let mut changed = false;
    let mut last = None;
    let mut keep = |child: &mut Value| {
        if remove {
            changed = true;
        } else if let Effect::Changed { original } = visit(child) {
            changed = true;
            last = original.or(last.take());
        }
        !remove
    };
    match value {
        Value::Object(map) => map.retain(|_, child| keep(child)),
        Value::Array(items) => items.retain_mut(keep),
        _ => {}
    }
    if changed {
        Effect::Changed { original: last }
    } else {
        Effect::Unchanged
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
        Change::Match(matcher) => edit_header(headers, name, |value| {
            HeaderValue::from_str(&matcher.replace(value.to_str().ok()?)?).ok()
        }),
        Change::Merge(next) => {
            let values = || headers.get_all(name).iter().filter_map(|v| v.to_str().ok());
            let next = next.to_str().unwrap_or_default().trim();
            if values()
                .flat_map(|v| v.split(','))
                .any(|v| v.trim() == next)
            {
                return false;
            }
            let all: Vec<_> = values().chain([next]).collect();
            let Ok(all) = HeaderValue::from_str(&all.join(",")) else {
                return false;
            };
            headers.insert(name.clone(), all);
            true
        }
        Change::Insert(_) => false,
    }
}

fn replace_header(
    headers: &mut HeaderMap,
    name: &HeaderName,
    from: &[u8],
    to: &HeaderValue,
) -> bool {
    edit_header(headers, name, |value| {
        (value.as_bytes() == from && value != to).then(|| to.clone())
    })
}

fn edit_header(
    headers: &mut HeaderMap,
    name: &HeaderName,
    next: impl Fn(&HeaderValue) -> Option<HeaderValue>,
) -> bool {
    let Entry::Occupied(mut entry) = headers.entry(name) else {
        return false;
    };
    let mut changed = false;
    for value in entry.iter_mut() {
        if let Some(next) = next(value) {
            *value = next;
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
                Change::Set(to) if value != *to => replacement = Some(Cow::Borrowed(to.as_str())),
                Change::Replace(from, to) if value == *from && from != to => {
                    replacement = Some(Cow::Borrowed(to.as_str()));
                }
                Change::Match(matcher) => replacement = matcher.replace(&value).map(Cow::Owned),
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
                out.push_str(&encode(&text));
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
