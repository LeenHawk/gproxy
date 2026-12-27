//! The settings of a Responses request, which every response to it repeats.
//!
//! They belong to the document around an answer. Codecs of single items never see them.
//! The input is not one of them, so a long history is not kept until the answer ends.
use serde_json::{Map, Value};

/// Settings that this request alone decides. The service tier and cache policy are
/// reported by the upstream, and a conversation belongs to the gateway.
const REPEATED: &[&str] = &[
    "instructions",
    "max_output_tokens",
    "max_tool_calls",
    "metadata",
    "parallel_tool_calls",
    "prompt_cache_key",
    "prompt_cache_retention",
    "reasoning",
    "safety_identifier",
    "temperature",
    "text",
    "tool_choice",
    "tools",
    "top_logprobs",
    "top_p",
    "truncation",
    "user",
];

#[derive(Clone, Default)]
pub(crate) struct Settings(Map<String, Value>);

impl Settings {
    pub fn of(request: &Value) -> Self {
        let mut settings = Map::new();
        for name in REPEATED {
            if let Some(value) = request.get(name).filter(|value| !value.is_null()) {
                settings.insert((*name).into(), value.clone());
            }
        }
        if let Some(Value::Array(tools)) = settings.get_mut("tools") {
            for tool in tools {
                redact(tool);
                // A response always states both, even as null.
                if tool["type"] == "function"
                    && let Some(tool) = tool.as_object_mut()
                {
                    for name in ["parameters", "strict"] {
                        tool.entry(name).or_insert(Value::Null);
                    }
                }
            }
        }
        Self(settings)
    }

    /// Replace the defaults of a response document.
    pub fn apply(self, response: &mut Value) {
        if let Some(response) = response.as_object_mut() {
            response.extend(self.0);
        }
    }
}

/// Credentials and inline files only serve the tool. Schemas are not searched, because
/// their keys are the names of arguments.
fn redact(tool: &mut Value) {
    let Some(tool) = tool.as_object_mut() else {
        return;
    };
    match tool.get("type").and_then(Value::as_str) {
        Some("mcp") => {
            tool.remove("authorization");
            tool.remove("headers");
            // Paths and queries of hosted servers can hold keys.
            if let Some(server) = tool.remove("server_url")
                && let Some(url) = server.as_str().and_then(|url| url::Url::parse(url).ok())
                && url.has_host()
            {
                tool.insert(
                    "server_url".into(),
                    url.origin().ascii_serialization().into(),
                );
            }
        }
        Some("shell") => {
            if let Some(environment) = tool.get_mut("environment") {
                container(environment);
            }
        }
        Some("code_interpreter") => {
            if let Some(value) = tool.get_mut("container") {
                container(value);
            }
        }
        Some("image_generation") => {
            if let Some(Value::Object(mask)) = tool.get_mut("input_image_mask") {
                mask.remove("image_url");
            }
        }
        Some("namespace") => {
            if let Some(Value::Array(members)) = tool.get_mut("tools") {
                members.iter_mut().for_each(redact);
            }
        }
        _ => {}
    }
}

fn container(value: &mut Value) {
    if let Some(Value::Object(policy)) = value.get_mut("network_policy") {
        policy.remove("domain_secrets");
    }
    if let Some(Value::Array(skills)) = value.get_mut("skills") {
        for skill in skills {
            if let Some(data) = skill.pointer_mut("/source/data") {
                *data = "".into();
            }
        }
    }
}
