//! Reads a native JSON object field by field, so that whatever remains is unknown.
use super::{Report, Result, error};
use serde_json::{Map, Value};

pub(super) struct Fields {
    map: Map<String, Value>,
    /// The location without indices, as shown in errors and reports.
    pub at: &'static str,
}

impl Fields {
    pub fn new(value: Value, at: &'static str) -> Result<Self> {
        match value {
            Value::Object(map) => Ok(Self { map, at }),
            _ => Err(error(at, "expected an object")),
        }
    }

    fn error(&self, key: &str, reason: &str) -> crate::ConversionError {
        error(&format!("{}.{key}", self.at), reason)
    }

    /// Null and absent are the same. Protobuf JSON accepts both spellings of a name.
    pub fn take(&mut self, key: &str) -> Option<Value> {
        let value = self.map.remove(key).or_else(|| {
            let snake = snake(key)?;
            self.map.remove(&snake)
        });
        value.filter(|value| !value.is_null())
    }

    pub fn string(&mut self, key: &str) -> Result<Option<String>> {
        match self.take(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(self.error(key, "expected a string")),
        }
    }

    pub fn need(&mut self, key: &str) -> Result<String> {
        self.string(key)?
            .ok_or_else(|| self.error(key, "required field is missing"))
    }

    /// Upstreams leave out empty text or send null for it.
    pub fn text(&mut self, key: &str) -> Result<String> {
        Ok(self.string(key)?.unwrap_or_default())
    }

    pub fn list(&mut self, key: &str) -> Result<Vec<Value>> {
        match self.take(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(list)) => Ok(list),
            Some(_) => Err(self.error(key, "expected an array")),
        }
    }

    pub fn strings(&mut self, key: &str) -> Result<Vec<String>> {
        let list = self.list(key)?.into_iter().map(|value| match value {
            Value::String(text) => Ok(text),
            _ => Err(self.error(key, "expected an array of strings")),
        });
        list.collect()
    }

    pub fn count(&mut self, key: &str) -> Result<Option<u64>> {
        let Some(value) = self.take(key) else {
            return Ok(None);
        };
        let count = value.as_u64();
        count
            .map(Some)
            .ok_or_else(|| self.error(key, "expected a nonnegative integer"))
    }

    pub fn index(&mut self, key: &str) -> Result<Option<usize>> {
        Ok(self
            .count(key)?
            .and_then(|count| usize::try_from(count).ok()))
    }

    pub fn flag(&mut self, key: &str) -> Option<bool> {
        self.take(key)?.as_bool()
    }

    /// An object field, absent when missing.
    pub fn object(&mut self, key: &str, at: &'static str) -> Result<Option<Self>> {
        self.take(key).map(|value| Self::new(value, at)).transpose()
    }

    /// Fields that repeat the request or repeat other fields.
    pub fn skip(&mut self, keys: &[&str]) {
        for key in keys {
            self.take(key);
        }
    }

    /// Fields the client would have seen in its own protocol.
    pub fn lost(&mut self, keys: &[&'static str], reason: &'static str, report: &mut Report) {
        for key in keys {
            if self.take(key).is_some_and(|value| !is_empty(&value)) {
                report.loss(key, reason);
            }
        }
    }

    pub fn ignored(&mut self, keys: &[&'static str], reason: &'static str, report: &mut Report) {
        for key in keys {
            if self.take(key).is_some() {
                report.ignored(key, reason);
            }
        }
    }

    pub fn finish(self, report: &mut Report) {
        for (key, value) in &self.map {
            if !value.is_null() {
                report.unknown(&format!("{}.{key}", self.at));
            }
        }
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn snake(key: &str) -> Option<String> {
    if !key.contains(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    let mut out = String::with_capacity(key.len() + 4);
    for letter in key.chars() {
        if letter.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(letter.to_ascii_lowercase());
    }
    Some(out)
}
