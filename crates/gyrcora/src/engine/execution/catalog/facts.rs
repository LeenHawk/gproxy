//! Model entries with what is known about the models behind a public name.
use super::{Runtime, c, g, o};
use crate::{Error, engine::routing::Provider, store::Facts};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;

const OWNER: &str = "gyrcora";
/// Codex refuses a model without instructions.
const INSTRUCTIONS: &str = "You are Codex, a coding agent. Work with the user in the current \
    workspace, follow repository instructions, and complete the requested task carefully.";

pub(super) struct Known(HashMap<(String, String), Facts>);

impl Known {
    pub async fn load(rt: &Runtime, providers: &[&Provider]) -> Result<Self, Error> {
        let ids: Vec<_> = providers.iter().map(|p| p.id.as_str()).collect();
        let rows = rt
            .store
            .model_facts(&ids)
            .await
            .map_err(|_| Error::Unavailable)?;
        let known = rows.into_iter().map(|row| {
            let facts = row.merged();
            ((row.provider, row.model), facts)
        });
        Ok(Self(known.collect()))
    }

    /// A name that several models serve only has what they agree on.
    pub fn of(&self, providers: &[&Provider], name: &str) -> Facts {
        let mut sources = providers.iter().flat_map(|provider| {
            provider.natives(name).map(|model| {
                let key = (provider.id.clone(), model.clone());
                self.0.get(&key)
            })
        });
        let mut common = sources.next().flatten().cloned().unwrap_or_default();
        for source in sources {
            common.retain(|key, value| source.is_some_and(|facts| facts.get(key) == Some(value)));
        }
        common.retain(|_, value| !value.is_null());
        common
    }
}

/// The entry with its facts, or without them if they do not fit its type.
fn complete<T: DeserializeOwned>(base: Value, facts: Facts) -> T {
    let mut entry = base.clone();
    if let Some(entry) = entry.as_object_mut() {
        entry.extend(facts);
    }
    serde_json::from_value(entry)
        .or_else(|_| serde_json::from_value(base))
        .expect("the required fields are set")
}

fn pick(facts: &Facts, fields: &[(&str, &str)]) -> Facts {
    let found = fields
        .iter()
        .filter_map(|(from, to)| Some(((*to).to_owned(), facts.get(*from)?.clone())));
    found.collect()
}

pub(super) fn openai(name: &str, facts: Facts) -> o::Model {
    let same = [
        "created",
        "owned_by",
        "shutdown_date",
        "display_name",
        "description",
        "context_window",
        "max_context_window",
        "max_output_tokens",
        "thinking_supported",
        "input_modalities",
        "output_modalities",
        "supported_parameters",
        "reasoning_levels",
        "supported_reasoning_levels",
        "default_reasoning_level",
        "service_tiers",
        "default_service_tier",
    ];
    let base = json!({"id": name, "created": 0, "object": "model", "owned_by": OWNER});
    complete(base, pick(&facts, &same.map(|field| (field, field))))
}

pub(super) fn claude(name: &str, facts: Facts) -> c::ModelInfo {
    // The epoch stands for an unknown date.
    let base = json!({
        "id": name,
        "allowed_fallback_models": null,
        "capabilities": null,
        "created_at": "1970-01-01T00:00:00Z",
        "display_name": name,
        "max_input_tokens": null,
        "max_tokens": null,
        "type": "model",
    });
    let fields = [
        ("created_at", "created_at"),
        ("display_name", "display_name"),
        ("context_window", "max_input_tokens"),
        ("max_output_tokens", "max_tokens"),
        ("capabilities", "capabilities"),
    ];
    complete(base, pick(&facts, &fields))
}

pub(super) fn gemini(name: &str, facts: Facts) -> g::Model {
    let base = json!({
        "name": format!("models/{name}"),
        "baseModelId": name,
        "version": "",
        "displayName": name,
    });
    let fields = [
        ("base_model_id", "baseModelId"),
        ("version", "version"),
        ("display_name", "displayName"),
        ("description", "description"),
        ("context_window", "inputTokenLimit"),
        ("max_output_tokens", "outputTokenLimit"),
        ("generation_methods", "supportedGenerationMethods"),
        ("thinking_supported", "thinking"),
    ];
    complete(base, pick(&facts, &fields))
}

/// Codex keeps its bundled catalog if this list is empty, which serves its
/// users better than entries without any facts.
pub(super) fn codex<'a>(models: impl Iterator<Item = (&'a str, Facts)>) -> Vec<o::Model> {
    let models: Vec<_> = models.collect();
    if models.iter().all(|(_, facts)| facts.is_empty()) {
        return Vec::new();
    }
    let project = |(name, mut facts): (&str, Facts)| {
        let base = json!({
            "slug": name,
            "display_name": name,
            "description": null,
            "supported_reasoning_levels": [],
            "shell_type": "default",
            "visibility": "list",
            "supported_in_api": true,
            "priority": 0,
            "support_verbosity": false,
            "supports_reasoning_summary_parameter": false,
            "truncation_policy": {"mode": "bytes", "limit": 10000},
            "experimental_supported_tools": [],
            "input_modalities": ["text"],
            "base_instructions": INSTRUCTIONS,
        });
        for field in ["id", "slug", "object", "created", "owned_by"] {
            facts.remove(field);
        }
        let instructions = facts.remove("instructions");
        let template = facts
            .get("model_messages")
            .is_some_and(|messages| messages["instructions_template"].is_string());
        if !template && let Some(instructions) = instructions {
            facts.entry("base_instructions").or_insert(instructions);
        }
        if let Some(Value::Array(modalities)) = facts.get_mut("input_modalities") {
            modalities.retain(|value| matches!(value.as_str(), Some("text" | "image" | "audio")));
        }
        let mut model: o::Model = complete(base, facts);
        // The template replaces them, and Codex limits the size of the catalog.
        if template {
            model.base_instructions = None;
        }
        model.rest.clear();
        model
    };
    models.into_iter().map(project).collect()
}
