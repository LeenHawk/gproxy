//! Reads a native JSON object field by field.
//! Every declared field is taken out, so whatever remains is unknown and gets reported.
use super::Result;
use crate::{ConversionError, generation::Report};
use gyrcora_ir::generation::Field;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::fmt;

/// Location in the source body. Built on the stack, formatted only for errors and reports.
#[derive(Clone, Copy)]
pub(crate) enum Path<'a> {
    Root,
    Key(&'a Path<'a>, &'a str),
    Index(&'a Path<'a>, usize),
}

impl<'a> Path<'a> {
    pub fn key(&'a self, key: &'a str) -> Path<'a> {
        Path::Key(self, key)
    }

    pub fn index(&'a self, index: usize) -> Path<'a> {
        Path::Index(self, index)
    }

    pub fn error(&self, reason: impl Into<String>) -> ConversionError {
        crate::generation::error(&self.to_string(), reason)
    }
}

impl fmt::Display for Path<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Path::Root => Ok(()),
            Path::Key(Path::Root, key) => f.write_str(key),
            Path::Key(parent, key) => write!(f, "{parent}.{key}"),
            Path::Index(parent, index) => write!(f, "{parent}[{index}]"),
        }
    }
}

pub(crate) struct Fields<'a> {
    map: Map<String, Value>,
    pub at: &'a Path<'a>,
}

impl<'a> Fields<'a> {
    pub fn new(value: Value, at: &'a Path<'a>) -> Result<Self> {
        match value {
            Value::Object(map) => Ok(Self { map, at }),
            _ => Err(at.error("expected an object")),
        }
    }

    /// Protobuf JSON accepts both spellings of a field. Values are left alone.
    pub fn camel(value: Value, at: &'a Path<'a>) -> Result<Self> {
        let mut fields = Self::new(value, at)?;
        if fields.map.keys().any(|key| {
            key.char_indices()
                .any(|(index, letter)| index > 0 && letter == '_')
        }) {
            fields.map = std::mem::take(&mut fields.map)
                .into_iter()
                .map(|(key, value)| (camel(&key), value))
                .collect();
        }
        Ok(fields)
    }

    pub fn has(&self, key: &str) -> bool {
        self.map.get(key).is_some_and(|value| !value.is_null())
    }

    /// Null and absent are the same here. Use `field` where the difference matters.
    pub fn take(&mut self, key: &str) -> Option<Value> {
        self.map.remove(key).filter(|value| !value.is_null())
    }

    pub fn get<T: DeserializeOwned>(&mut self, key: &str) -> Result<Option<T>> {
        self.take(key)
            .map(|value| parse(value, &self.at.key(key)))
            .transpose()
    }

    pub fn required<T: DeserializeOwned>(&mut self, key: &str) -> Result<T> {
        self.get(key)?
            .ok_or_else(|| self.at.key(key).error("required field is missing"))
    }

    pub fn field<T: DeserializeOwned>(&mut self, key: &str) -> Result<Field<T>> {
        match self.map.remove(key) {
            None => Ok(Field::Absent),
            Some(Value::Null) => Ok(Field::Null),
            Some(value) => parse(value, &self.at.key(key)).map(Field::Value),
        }
    }

    pub fn array(&mut self, key: &str) -> Result<Vec<Value>> {
        match self.take(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(values)) => Ok(values),
            Some(_) => Err(self.at.key(key).error("expected an array")),
        }
    }

    /// Declared fields without an IR counterpart whose absence changes the result.
    /// Names are full static paths; the last segment is the key.
    pub fn lost(&mut self, fields: &[&'static str], reason: &'static str, report: &mut Report) {
        for field in fields {
            if self.take(leaf(field)).is_some() {
                report.loss(field, reason);
            }
        }
    }

    /// Declared fields whose absence does not change the generated content.
    pub fn ignored(&mut self, fields: &[&'static str], reason: &'static str, report: &mut Report) {
        for field in fields {
            if self.take(leaf(field)).is_some() {
                report.ignored(field, reason);
            }
        }
    }

    pub fn finish(self, report: &mut Report) {
        for key in self.map.keys() {
            report.unknown(&self.at.key(key).to_string());
        }
    }
}

fn camel(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for (index, letter) in key.char_indices() {
        if letter == '_' && index > 0 {
            upper = true;
        } else if std::mem::take(&mut upper) {
            out.push(letter.to_ascii_uppercase());
        } else {
            out.push(letter);
        }
    }
    out
}

fn leaf(field: &str) -> &str {
    field.rsplit('.').next().unwrap_or(field)
}

/// The JSON error text can quote the value, so only the expected type is reported.
pub(crate) fn parse<T: DeserializeOwned>(value: Value, at: &Path<'_>) -> Result<T> {
    serde_json::from_value(value).map_err(|_| at.error(format!("expected {}", expected::<T>())))
}

fn expected<T>() -> &'static str {
    let name = std::any::type_name::<T>();
    match name {
        "bool" => "a boolean",
        "u32" | "u64" => "a nonnegative integer",
        "i64" => "an integer",
        "f64" => "a number",
        "alloc::string::String" => "a string",
        _ if name.contains("Vec<") => "an array of the declared element type",
        _ => "the declared type",
    }
}

/// Writes only fields that have a value.
pub(crate) fn put<T: Into<Value>>(map: &mut Map<String, Value>, key: &str, value: Option<T>) {
    if let Some(value) = value {
        map.insert(key.into(), value.into());
    }
}

/// In every supported protocol an explicit null request control means its default.
pub(crate) fn value<T>(field: Field<T>) -> Option<T> {
    match field {
        Field::Value(value) => Some(value),
        Field::Absent | Field::Null => None,
    }
}

pub(crate) fn field<T>(value: Option<T>) -> Field<T> {
    value.map_or(Field::Absent, Field::Value)
}
