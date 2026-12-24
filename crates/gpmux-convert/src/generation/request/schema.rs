//! Gemini's typed OpenAPI schema subset, and OpenAI's strict schema subset.
use super::{
    Result,
    fields::{Fields, Path},
};
use crate::generation::Report;
use serde_json::{Map, Value};

/// Converts a typed Gemini schema to JSON Schema. Raw schema fields need no conversion.
pub(super) fn from_gemini(schema: Value, at: &Path<'_>, report: &mut Report) -> Result<Value> {
    let mut fields = Fields::camel(schema, at)?;
    let mut out = Map::new();
    let nullable = fields.get::<bool>("nullable")? == Some(true);
    if let Some(kind) = fields.get::<String>("type")? {
        let kind = kind.to_ascii_lowercase();
        if kind != "type_unspecified" {
            let kind = if nullable && kind != "null" {
                Value::from(vec![kind, "null".to_owned()])
            } else {
                kind.into()
            };
            out.insert("type".into(), kind);
        }
    }
    for key in [
        "format",
        "title",
        "description",
        "pattern",
        "enum",
        "required",
        "minimum",
        "maximum",
        "default",
    ] {
        if let Some(value) = fields.take(key) {
            out.insert(key.into(), value);
        }
    }
    // The enum of a nullable field has to list null itself in JSON Schema.
    if nullable && let Some(Value::Array(values)) = out.get_mut("enum") {
        values.push(Value::Null);
    }
    // Protobuf JSON writes int64 bounds as strings.
    for key in [
        "minItems",
        "maxItems",
        "minLength",
        "maxLength",
        "minProperties",
        "maxProperties",
    ] {
        let Some(value) = fields.take(key) else {
            continue;
        };
        let bound = value
            .as_u64()
            .or_else(|| value.as_str()?.parse().ok())
            .ok_or_else(|| at.key(key).error("expected a nonnegative integer"))?;
        out.insert(key.into(), bound.into());
    }
    if let Some(example) = fields.take("example") {
        out.insert("examples".into(), Value::Array(vec![example]));
    }
    if let Some(properties) = fields.get::<Map<String, Value>>("properties")? {
        let parent = at.key("properties");
        let properties = properties
            .into_iter()
            .map(|(name, value)| {
                let value = from_gemini(value, &parent.key(&name), report)?;
                Ok((name, value))
            })
            .collect::<Result<Map<_, _>>>()?;
        out.insert("properties".into(), Value::Object(properties));
    }
    if let Some(items) = fields.take("items") {
        out.insert(
            "items".into(),
            from_gemini(items, &at.key("items"), report)?,
        );
    }
    let variants = fields.array("anyOf")?;
    if !variants.is_empty() {
        let parent = at.key("anyOf");
        let variants = variants
            .into_iter()
            .enumerate()
            .map(|(index, value)| from_gemini(value, &parent.index(index), report))
            .collect::<Result<Vec<_>>>()?;
        out.insert("anyOf".into(), Value::Array(variants));
    }
    fields.ignored(
        &["schema.propertyOrdering"],
        "JSON Schema does not order properties",
        report,
    );
    fields.finish(report);
    Ok(Value::Object(out))
}

/// OpenAI rejects a strict schema unless every object is closed and every property required.
pub(super) fn openai_strict(schema: &Value) -> bool {
    match schema {
        Value::Object(map) => {
            let closed = match map.get("properties") {
                Some(Value::Object(properties)) => {
                    let required = map.get("required").and_then(Value::as_array);
                    map.get("additionalProperties") == Some(&Value::Bool(false))
                        && properties.keys().all(|name| {
                            required.is_some_and(|list| {
                                list.iter().any(|item| item.as_str() == Some(name))
                            })
                        })
                        && properties.values().all(openai_strict)
                }
                Some(_) => false,
                None => {
                    map.get("type").and_then(Value::as_str) != Some("object")
                        || map.get("additionalProperties") == Some(&Value::Bool(false))
                }
            };
            closed
                && ["items", "anyOf"]
                    .iter()
                    .all(|key| map.get(*key).is_none_or(openai_strict))
                && ["$defs", "definitions"].iter().all(|key| {
                    map.get(*key)
                        .and_then(Value::as_object)
                        .is_none_or(|defs| defs.values().all(openai_strict))
                })
        }
        Value::Array(values) => values.iter().all(openai_strict),
        _ => true,
    }
}
