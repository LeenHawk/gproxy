//! Both Gemini operations count the same things under different names, so the totals are
//! worked out once, by the generation codec.
use crate::Applied as Report;
use crate::{generation::response::usage, interactions::Result};
use gyrcora_ir::generation::Usage;
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};

const COUNTS: [(&str, &str); 6] = [
    ("total_input_tokens", "promptTokenCount"),
    ("total_cached_tokens", "cachedContentTokenCount"),
    ("total_output_tokens", "candidatesTokenCount"),
    ("total_thought_tokens", "thoughtsTokenCount"),
    ("total_tool_use_tokens", "toolUsePromptTokenCount"),
    ("total_tokens", "totalTokenCount"),
];

const DETAILS: [(&str, &str); 2] = [
    ("input_tokens_by_modality", "promptTokensDetails"),
    ("output_tokens_by_modality", "candidatesTokensDetails"),
];

/// Counts the client has no place for. Billing reads them from the native bytes.
const REST: [&str; 4] = [
    "initial_input_tokens",
    "cached_tokens_by_modality",
    "tool_use_tokens_by_modality",
    "grounding_tool_count",
];

pub(super) fn decode(usage: Option<Value>, report: &mut Report) -> Result<Option<Usage>> {
    let Some(Value::Object(mut native)) = usage else {
        return Ok(None);
    };
    let mut out = Map::new();
    for (from, to) in COUNTS {
        if let Some(count) = native.remove(from) {
            out.insert(to.into(), count);
        }
    }
    for (from, to) in DETAILS {
        let Some(Value::Array(details)) = native.remove(from) else {
            continue;
        };
        let details = details.iter().map(|detail| {
            let modality = detail["modality"].as_str().unwrap_or_default();
            json!({ "modality": modality.to_uppercase(), "tokenCount": detail["tokens"] })
        });
        out.insert(to.into(), details.collect());
    }
    for name in native.keys().filter(|name| !REST.contains(&name.as_str())) {
        report.unknown(&format!("usage.{name}"));
    }
    usage::decode(Dialect::Gemini, Some(out.into()), report)
}

pub(super) fn encode(usage: Usage, report: &mut Report) -> Result<Option<Value>> {
    let Value::Object(mut native) = usage::encode(Dialect::Gemini, usage, report)? else {
        return Ok(None);
    };
    let mut out = Map::new();
    for (to, from) in COUNTS {
        if let Some(count) = native.remove(from) {
            out.insert(to.into(), count);
        }
    }
    for (to, from) in DETAILS {
        let Some(Value::Array(details)) = native.remove(from) else {
            continue;
        };
        let details = details.iter().map(|detail| {
            let modality = detail["modality"].as_str().unwrap_or_default();
            json!({ "modality": modality.to_lowercase(), "tokens": detail["tokenCount"] })
        });
        out.insert(to.into(), details.collect());
    }
    Ok(Some(out.into()))
}
