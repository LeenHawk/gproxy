//! Gemini's typed OpenAPI schema subset, and the subsets that strict modes accept.
use super::{
    Result,
    fields::{Fields, Path},
};
use crate::generation::Report;
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Converts a typed Gemini schema to JSON Schema. Raw schema fields need no conversion.
///
/// The typed form cannot say whether an object is closed. Where Gemini enforces the
/// schema it only writes declared properties, which `enforced` spells out.
pub(super) fn from_gemini(
    schema: Value,
    enforced: bool,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<Value> {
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
    // OpenAPI names of number widths and of enums. Gemini gives them no effect, but a
    // strict mode refuses names it does not know.
    if out
        .get("format")
        .and_then(Value::as_str)
        .is_some_and(|name| matches!(name, "int32" | "int64" | "float" | "double" | "enum"))
    {
        out.remove("format");
        report.ignored("schema.format", "JSON Schema types have no such format");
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
                let value = from_gemini(value, enforced, &parent.key(&name), report)?;
                Ok((name, value))
            })
            .collect::<Result<Map<_, _>>>()?;
        out.insert("properties".into(), Value::Object(properties));
        if enforced {
            out.insert("additionalProperties".into(), false.into());
        }
    }
    if let Some(items) = fields.take("items") {
        out.insert(
            "items".into(),
            from_gemini(items, enforced, &at.key("items"), report)?,
        );
    }
    let variants = fields.array("anyOf")?;
    if !variants.is_empty() {
        let parent = at.key("anyOf");
        let mut variants = variants
            .into_iter()
            .enumerate()
            .map(|(index, value)| from_gemini(value, enforced, &parent.index(index), report))
            .collect::<Result<Vec<_>>>()?;
        // A nullable union without a type of its own takes null as one more variant.
        if nullable && !out.contains_key("type") {
            variants.push(serde_json::json!({ "type": "null" }));
        }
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

/// The schemas a target accepts together with `strict`. It refuses the whole request over
/// any other, so what its documentation does not list counts as outside.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Subset {
    OpenAi,
    Claude,
}

type Check = std::result::Result<(), &'static str>;

/// OpenAI's limits on objects within objects, and on names and enum values in total.
const NESTING: usize = 10;
const PROPERTIES: usize = 5000;
const CHOICES: usize = 1000;
/// Each definition can refer to the next, so only this bounds the recursion.
const REFERENCES: usize = 32;

/// Says why the schema is outside the subset.
pub(super) fn strict(subset: Subset, schema: &Value) -> Check {
    let root = schema.as_object().ok_or("the schema is not an object")?;
    if subset == Subset::OpenAi && root.get("type").is_none_or(|kind| kind != "object") {
        return Err("strict mode needs an object at the top level");
    }
    if subset == Subset::OpenAi && root.contains_key("anyOf") {
        return Err("strict mode has no alternatives at the top level");
    }
    let mut walk = Walk {
        subset,
        root,
        properties: 0,
        choices: 0,
        active: Vec::new(),
        done: HashSet::new(),
    };
    walk.schema(schema, 1)
}

struct Walk<'a> {
    subset: Subset,
    root: &'a Map<String, Value>,
    properties: usize,
    choices: usize,
    /// Definitions around the current schema, by address.
    active: Vec<*const Value>,
    done: HashSet<*const Value>,
}

impl<'a> Walk<'a> {
    fn schema(&mut self, schema: &'a Value, depth: usize) -> Check {
        let map = schema
            .as_object()
            .ok_or("strict mode has no boolean schemas")?;
        let openai = self.subset == Subset::OpenAi;
        for (key, value) in map {
            match key.as_str() {
                // `type`, `required` and `additionalProperties` are checked together below.
                "type"
                | "required"
                | "additionalProperties"
                | "const"
                | "title"
                | "description"
                | "$schema"
                | "pattern" => {}
                "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "multipleOf"
                | "maxItems"
                    if openai => {}
                "minItems" if openai || value.as_u64().is_some_and(|count| count <= 1) => {}
                "default" if !openai => {}
                "format" if value.as_str().is_some_and(|name| self.format(name)) => {}
                "enum" => {
                    let values = value.as_array().ok_or("an enum is not a list")?;
                    if values.iter().any(|v| v.is_object() || v.is_array()) {
                        return Err("strict mode has only plain enum values");
                    }
                    self.choices += values.len();
                }
                "properties" => {
                    let properties = value.as_object().ok_or("properties are not an object")?;
                    self.properties += properties.len();
                    for property in properties.values() {
                        self.schema(property, depth + 1)?;
                    }
                }
                "items" => self.schema(value, depth)?,
                "anyOf" => self.list(value, depth)?,
                "allOf" if !openai => {
                    if value
                        .as_array()
                        .is_some_and(|all| all.iter().any(|one| one.get("$ref").is_some()))
                    {
                        return Err("strict mode cannot combine references with allOf");
                    }
                    self.list(value, depth)?;
                }
                "$ref" => {
                    if openai && map.len() > 1 {
                        return Err("strict mode allows nothing next to a reference");
                    }
                    self.reference(value)?;
                }
                "$defs" | "definitions" if std::ptr::eq(map, self.root) => {
                    let definitions = value.as_object().ok_or("definitions are not an object")?;
                    for definition in definitions.values() {
                        self.definition(definition)?;
                    }
                }
                _ => return Err("strict mode does not support a keyword of the schema"),
            }
        }
        if openai && (self.properties > PROPERTIES || self.choices > CHOICES) {
            return Err("the schema is too large for strict mode");
        }
        let kinds = match map.get("type") {
            Some(Value::Array(kinds)) => kinds.as_slice(),
            Some(kind) => std::slice::from_ref(kind),
            None if ["anyOf", "$ref"].iter().any(|key| map.contains_key(*key)) => return Ok(()),
            None if !openai
                && ["allOf", "enum", "const"]
                    .iter()
                    .any(|key| map.contains_key(*key)) =>
            {
                return Ok(());
            }
            None => return Err("strict mode needs a type for every value"),
        };
        for kind in kinds {
            match kind.as_str() {
                Some("string" | "number" | "integer" | "boolean" | "null") => {}
                Some("array") if openai && !map.contains_key("items") => {
                    return Err("strict mode needs a schema for the items of an array");
                }
                Some("array") => {}
                Some("object") => self.object(map, depth)?,
                _ => return Err("the schema has an unknown type"),
            }
        }
        Ok(())
    }

    fn list(&mut self, value: &'a Value, depth: usize) -> Check {
        let schemas = value.as_array().ok_or("a combination is not a list")?;
        schemas
            .iter()
            .try_for_each(|schema| self.schema(schema, depth))
    }

    fn object(&self, map: &Map<String, Value>, depth: usize) -> Check {
        if map.get("additionalProperties") != Some(&Value::Bool(false)) {
            return Err("strict mode needs closed objects, but one accepts other properties");
        }
        if self.subset != Subset::OpenAi {
            return Ok(());
        }
        if depth > NESTING {
            return Err("the schema is nested too deeply for strict mode");
        }
        let required = map.get("required").and_then(Value::as_array);
        let required: HashSet<_> = required
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let properties = map.get("properties").and_then(Value::as_object);
        let count = properties.map_or(0, Map::len);
        let all = properties
            .into_iter()
            .flat_map(Map::keys)
            .all(|name| required.contains(name.as_str()));
        if !all || required.len() != count {
            return Err("strict mode requires every property, but one is optional");
        }
        Ok(())
    }

    fn reference(&mut self, target: &'a Value) -> Check {
        let target = target.as_str().ok_or("a reference is not text")?;
        if target == "#" {
            return self.recursive();
        }
        // Only definitions of the top level can be referred to.
        let definition = target
            .strip_prefix("#/")
            .and_then(|path| path.split_once('/'))
            .filter(|(list, _)| matches!(*list, "$defs" | "definitions"))
            .and_then(|(list, name)| {
                let name = name.replace("~1", "/").replace("~0", "~");
                self.root.get(list)?.get(name)
            })
            .ok_or("strict mode cannot resolve a reference")?;
        self.definition(definition)
    }

    fn definition(&mut self, definition: &'a Value) -> Check {
        let address = std::ptr::from_ref(definition);
        if self.active.contains(&address) {
            return self.recursive();
        }
        if self.done.contains(&address) {
            return Ok(());
        }
        if self.active.len() == REFERENCES {
            return Err("the references are nested too deeply for strict mode");
        }
        self.active.push(address);
        self.schema(definition, 1)?;
        self.active.pop();
        self.done.insert(address);
        Ok(())
    }

    fn recursive(&self) -> Check {
        match self.subset {
            Subset::OpenAi => Ok(()),
            Subset::Claude => Err("strict mode has no recursive schemas"),
        }
    }

    fn format(&self, name: &str) -> bool {
        match name {
            "date-time" | "time" | "date" | "duration" | "email" | "hostname" | "ipv4" | "ipv6"
            | "uuid" => true,
            "uri" => self.subset == Subset::Claude,
            _ => false,
        }
    }
}
