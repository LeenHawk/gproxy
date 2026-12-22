//! Opt-in discovery for buffered Anthropic Messages, after dialect conversion.
use serde_json::{Value, json};
use std::collections::HashSet;

const SEARCH: &str = "tool_search_tool_bm25";

pub(crate) fn apply(body: &mut Value, threshold: Option<usize>) {
    // Do not opt unknown deployments, legacy models or Haiku into a hosted tool.
    let model = body["model"].as_str().unwrap_or_default();
    if ![
        "claude-opus-4-5",
        "claude-opus-4-6",
        "claude-opus-4-7",
        "claude-opus-4-8",
        "claude-sonnet-4-5",
        "claude-sonnet-4-6",
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-fable-5",
    ]
    .iter()
    .any(|prefix| {
        model == *prefix
            || model
                .strip_prefix(*prefix)
                .is_some_and(|suffix| suffix.starts_with('-'))
    }) || body
        .get("fallback_credit_token")
        .is_some_and(|v| !v.is_null())
        || body.get("tool_choice").is_some_and(|v| v["type"] != "auto")
    {
        return;
    }
    let Some(tools) = body.get("tools").and_then(Value::as_array) else {
        return;
    };
    // Leave explicit loading policies and existing search tools to their owner.
    if tools.len() < threshold.unwrap_or(30).max(1)
        || tools.iter().any(|tool| {
            tool.get("defer_loading").is_some()
                || tool["type"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("tool_search_tool_"))
                || matches!(
                    tool["name"].as_str(),
                    Some(SEARCH | "tool_search_tool_regex" | "ToolSearch")
                )
        })
    {
        return;
    }

    // Chat Completions history retains ordinary calls but not server search
    // results. Keep tools already called in this history directly available.
    let mut used = HashSet::new();
    for message in body["messages"].as_array().into_iter().flatten() {
        for block in message["content"].as_array().into_iter().flatten() {
            if block["type"] == "tool_use"
                && let Some(name) = block["name"].as_str()
            {
                used.insert(name.to_owned());
            }
        }
    }
    let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) else {
        return;
    };
    let mut deferred = false;
    for tool in tools.iter_mut() {
        let Some(name) = tool["name"].as_str() else {
            continue;
        };
        if !matches!(tool["type"].as_str(), None | Some("custom"))
            || !tool["input_schema"].is_object()
            || tool.get("cache_control").is_some()
            || tool.get("allowed_callers").is_some()
            || used.contains(name)
            || matches!(name, "Read" | "Write" | "Edit" | "Glob" | "Grep" | "Bash")
        {
            continue;
        }
        tool["defer_loading"] = json!(true);
        deferred = true;
    }
    if deferred {
        tools.push(json!({"type":"tool_search_tool_bm25_20251119", "name": SEARCH}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(n: usize) -> Value {
        let tools: Vec<_> = (0..n)
            .map(|i| json!({"name":format!("lookup_{i}"),"input_schema":{"type":"object"}}))
            .collect();
        json!({"model":"claude-sonnet-4-6", "tools":tools, "cache_control":{"type":"ephemeral"}})
    }

    #[test]
    fn threshold_is_inclusive_and_search_is_idempotent() {
        let mut small = catalog(29);
        apply(&mut small, None);
        assert_eq!(small, catalog(29));
        let mut body = catalog(30);
        body["tools"][0]["name"] = json!("Read");
        body["tools"][1]["cache_control"] = json!({"type":"ephemeral"});
        body["tools"][2] = json!({"type":"web_search_20250305","name":"web_search"});
        let before = body.clone();
        apply(&mut body, None);
        assert_eq!(body["cache_control"], before["cache_control"]);
        for i in 0..3 {
            assert_eq!(body["tools"][i], before["tools"][i]);
        }
        assert_eq!(body["tools"][3]["defer_loading"], true);
        assert_eq!(body["tools"][30]["name"], SEARCH);
        let once = body.clone();
        apply(&mut body, None);
        assert_eq!(body, once);
    }

    #[test]
    fn discovery_preserves_adaptive_thinking_and_auto_choice_on_5_6() {
        for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
            let mut body = catalog(30);
            body["model"] = json!(model);
            body["thinking"] = json!({"type":"adaptive", "display":"titles"});
            body["tool_choice"] = json!({"type":"auto"});
            let before = body.clone();
            apply(&mut body, None);
            assert_eq!(body["tools"][30]["name"], SEARCH);
            assert_eq!(body["tools"][0]["defer_loading"], true);
            assert_eq!(body["thinking"], before["thinking"]);
            assert_eq!(body["tool_choice"], before["tool_choice"]);
        }
    }

    #[test]
    fn preserves_explicit_policies_and_ineligible_requests() {
        for (path, value) in [
            ("/model", json!("unknown")),
            ("/tool_choice", json!({"type":"tool", "name":"lookup_0"})),
            ("/fallback_credit_token", json!("credit")),
            ("/tools/0/defer_loading", json!(false)),
            ("/tools/0/type", json!("tool_search_tool_regex_20251119")),
            ("/tools/0/name", json!("ToolSearch")),
        ] {
            let mut body = catalog(2);
            let (parent, field) = path.rsplit_once('/').unwrap();
            body.pointer_mut(parent).unwrap()[field] = value;
            let before = body.clone();
            apply(&mut body, Some(2));
            assert_eq!(body, before);
        }
        let mut body = catalog(1);
        body["tools"][0]["name"] = json!("Bash");
        let before = body.clone();
        apply(&mut body, Some(1));
        assert_eq!(body, before);
    }
}
