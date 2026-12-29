//! The request shape the CLI's own Code Assist calls have, applied to the
//! client's Gemini body once it sits under `request`.
//!
//! Always on, because none of it changes what the model is asked:
//!
//! - Claude Code's `x-anthropic-billing-header:` line is dropped from the
//!   system instruction (see [`strip_billing_line`]).
//! - The system instruction is spelled `systemInstruction` with
//!   `role: "user"`, one text part and no blank ones, as the CLI's Go protojson
//!   encoder writes it (CLI 1.5.4 capture,
//!   `samples/antigravity-cli-1.5.4/capture-2026-11-10.jsonl`, for the agent
//!   and the checkpoint calls alike).
//! - A proto `parameters` schema names its types by the `Type` enum's
//!   upper-case names (`OBJECT`, `STRING`), which is how the CLI declares
//!   every tool, for Gemini and Claude models alike. `parametersJsonSchema`
//!   is JSON Schema and keeps its lower-case types.
//!
//! Framing, by the agent the call presents as (`requestType`, CLI 1.5.20
//! capture `samples/antigravity-cli-1.5.20/capture-custom-agent-2026-12-01.jsonl`):
//!
//! - A custom agent (`custom_agent`) sends its own prompt and nothing else as
//!   the system instruction, enclosed in `<System Prompt>` tags; with
//!   `excludeDefaultComponents` there is no Antigravity identity.
//! - The built-in agent (`agent`) opens it with the CLI's identity block. CLI 1.5.20 renders
//!   it from the `antigravity_identity` template (the non-autonomous variant
//!   without the `generic-system-prompt` experiment, which is what the
//!   captured IDE agent sent); the template's lint link names the identity
//!   the Code Assist prediction service's abuse configuration keeps under the
//!   same key.
//! - Both enclose each user turn that carries the user's own text in
//!   `<USER_REQUEST>` tags. Only the current custom-agent turn gets a
//!   timestamp. The gateway knows UTC, not the caller's time zone.

use serde_json::{Map, Value, json};

/// `antigravity_identity` as the CLI renders it for an interactive agent.
const IDENTITY: &str = concat!(
    "<identity>\n",
    "You are Antigravity, a powerful agentic AI coding assistant designed by the Google Deepmind team working on Advanced Agentic Coding.\n",
    "You are pair programming with a USER to solve their coding task. The task may require creating a new codebase, modifying or debugging an existing codebase, or simply answering a question.\n",
    "The USER will send you requests, which you must always prioritize addressing. User requests are enclosed within <USER_REQUEST> tags.\n",
    "</identity>"
);
/// The sentence both renderings of the template open with; a system
/// instruction that already carries it presents as Antigravity.
const IDENTITY_MARK: &str = "You are Antigravity, a powerful agentic AI";

const REQUEST_OPEN: &str = "<USER_REQUEST>\n";
const REQUEST_CLOSE: &str = "\n</USER_REQUEST>";
const PROMPT_OPEN: &str = "<System Prompt>\n";
const PROMPT_CLOSE: &str = "\n</System Prompt>";

/// The always-on pass over `envelope.request`.
pub(super) fn request(request: &mut Value) {
    strip_billing_line(request);
    let Some(object) = request.as_object_mut() else {
        return;
    };
    // An operator's `system_text` rewrite always writes the camel spelling,
    // so a client that sent the snake one can arrive with both: the rule's
    // parts lead.
    if let Some(snake) = object.remove("system_instruction") {
        let merged = match object.remove("systemInstruction") {
            Some(Value::Object(mut camel)) => {
                let tail = snake.get("parts").and_then(Value::as_array).cloned();
                if let Some(Value::Array(parts)) = camel.get_mut("parts") {
                    parts.extend(tail.unwrap_or_default());
                } else if let Some(tail) = tail {
                    camel.insert("parts".into(), Value::Array(tail));
                }
                Value::Object(camel)
            }
            _ => snake,
        };
        object.insert("systemInstruction".into(), merged);
    }
    // A part a rewrite emptied would be refused by the Claude models
    // (`text.text: Field required`).
    if let Some(system) = object
        .get_mut("systemInstruction")
        .and_then(Value::as_object_mut)
    {
        if let Some(parts) = system.get_mut("parts").and_then(Value::as_array_mut) {
            parts.retain(|part| !is_empty_text(part));
            join_text(parts);
        }
        system.insert("role".into(), Value::from("user"));
    }
    if object
        .get("systemInstruction")
        .and_then(|system| system.get("parts"))
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        object.remove("systemInstruction");
    }
    upper_parameter_types(object);
}

/// The output limit a Gemini body (or a whole envelope) asks for, read
/// before the shared sanitizer strips it.
pub(super) fn output_limit(body: &Value) -> Option<u64> {
    let config = body
        .get("generationConfig")
        .or_else(|| body.pointer("/request/generationConfig"))?;
    ["maxOutputTokens", "max_output_tokens"]
        .iter()
        .find_map(|name| config.get(*name))
        .and_then(Value::as_u64)
}

/// Captured custom agents (CLI 1.6.4 Carbon and 1.5.20 Flash). Other
/// models keep their own settings. Never replace an explicit thinking policy.
pub(super) fn generation_defaults(
    request: &mut Map<String, Value>,
    model: &str,
    limit: Option<u64>,
) {
    let output = match model {
        "gemini-4-carbon-medium" => limit.unwrap_or(262_144),
        "gemini-3.8-flash-medium" => limit.unwrap_or(65_535),
        _ => match limit {
            Some(limit) => limit,
            None => return,
        },
    };
    let Some(config) = request
        .entry("generationConfig")
        .or_insert_with(|| json!({}))
        .as_object_mut()
    else {
        return;
    };
    config.insert("maxOutputTokens".into(), Value::from(output));
    if config.contains_key("thinkingConfig") {
        return;
    }
    let thinking = match model {
        "gemini-4-carbon-medium" => json!({"includeThoughts": true, "thinkingLevel": "MEDIUM"}),
        "gemini-3.8-flash-medium" if output > 1024 => {
            json!({"includeThoughts": true, "thinkingBudget": 1024})
        }
        _ => return,
    };
    config.insert("thinkingConfig".into(), thinking);
}

/// The prompt framing of an agent call; any other kind is left as sent.
pub(super) fn frame(kind: &str, object: &mut Map<String, Value>, model: &str, ms: i64) {
    match kind {
        "agent" => insert_identity(object),
        "custom_agent" => {
            if let Some(parts) = object
                .get_mut("systemInstruction")
                .and_then(|system| system.get_mut("parts"))
                .and_then(Value::as_array_mut)
            {
                enclose(parts, PROMPT_OPEN, PROMPT_CLOSE);
            }
        }
        _ => return,
    }
    if let Some(contents) = object.get_mut("contents").and_then(Value::as_array_mut) {
        let first_turn = contents.len() == 1;
        if let Some((current, history)) = contents.split_last_mut() {
            for turn in history {
                wrap_user_request(turn, None);
            }
            let metadata = (kind == "custom_agent").then_some((ms, first_turn, model));
            wrap_user_request(current, metadata);
        }
    }
}

fn insert_identity(request: &mut Map<String, Value>) {
    let system = request
        .entry("systemInstruction")
        .or_insert_with(|| json!({"role": "user", "parts": []}));
    let Some(system) = system.as_object_mut() else {
        return;
    };
    let Some(parts) = system
        .entry("parts")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
    else {
        return;
    };
    let text = |part: &Value| part.get("text").and_then(Value::as_str).map(str::to_owned);
    if parts
        .iter()
        .filter_map(text)
        .any(|text| text.contains(IDENTITY_MARK))
    {
        return;
    }
    // The CLI sends the whole prompt as one part, the identity first.
    match parts.first_mut() {
        Some(first) if first.get("thought").is_none() && text(first).is_some() => {
            let rest = text(first).unwrap_or_default();
            first["text"] = Value::String(match rest.is_empty() {
                true => IDENTITY.to_owned(),
                false => format!("{IDENTITY}\n{rest}"),
            });
        }
        _ => parts.insert(0, json!({"text": IDENTITY})),
    }
}

/// Encloses the text of a user turn the user wrote: a turn that answers a
/// tool call is the tool's.
fn wrap_user_request(content: &mut Value, metadata: Option<(i64, bool, &str)>) {
    if content.get("role").and_then(Value::as_str) != Some("user") {
        return;
    }
    let Some(parts) = content.get_mut("parts").and_then(Value::as_array_mut) else {
        return;
    };
    if parts
        .iter()
        .any(|part| part.get("functionResponse").is_some())
    {
        return;
    }
    let Some((ms, first_turn, model)) = metadata else {
        return enclose(parts, REQUEST_OPEN, REQUEST_CLOSE);
    };
    let mut close = REQUEST_CLOSE.to_owned();
    if let Ok(now) = time::OffsetDateTime::from_unix_timestamp(ms / 1000) {
        use std::fmt::Write;
        let _ = write!(
            close,
            "\n<ADDITIONAL_METADATA>\nThe current local time is: {}T{:02}:{:02}:{:02}Z.\n</ADDITIONAL_METADATA>",
            now.date(),
            now.hour(),
            now.minute(),
            now.second()
        );
    }
    if first_turn && model == "gemini-4-carbon-medium" {
        close.push_str("\n<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini Carbon (Medium). No need to comment on this change if the user doesn't ask about it. If reporting what model you are, please use a human readable name instead of the exact string.\n</USER_SETTINGS_CHANGE>");
    }
    enclose(parts, REQUEST_OPEN, &close);
}

/// Puts `open` before the first text part and `close` after the last, unless
/// the text already opens with the tag.
fn enclose(parts: &mut [Value], open: &str, close: &str) {
    let texts: Vec<usize> = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| part.get("thought").is_none())
        .filter(|(_, part)| part.get("text").is_some_and(Value::is_string))
        .map(|(index, _)| index)
        .collect();
    let (Some(&first), Some(&last)) = (texts.first(), texts.last()) else {
        return;
    };
    let opening = parts[first]["text"].as_str().unwrap_or_default();
    if opening.trim_start().starts_with(open.trim_end()) {
        return;
    }
    parts[first]["text"] = Value::String(format!("{open}{opening}"));
    let closing = parts[last]["text"].as_str().unwrap_or_default();
    parts[last]["text"] = Value::String(format!("{closing}{close}"));
}

/// Upper-cases the `type` of every proto schema under a declaration's
/// `parameters` (and `response`), following only the schema-valued keys so
/// a property that happens to be called `type` keeps its name.
fn upper_parameter_types(request: &mut Map<String, Value>) {
    let Some(tools) = request.get_mut("tools").and_then(Value::as_array_mut) else {
        return;
    };
    for declaration in tools
        .iter_mut()
        .filter_map(|tool| tool.get_mut("functionDeclarations"))
        .filter_map(Value::as_array_mut)
        .flatten()
    {
        for key in ["parameters", "response"] {
            if let Some(schema) = declaration.get_mut(key) {
                upper_schema(schema, 0);
            }
        }
    }
}

/// Deeper than any schema a client declares; a guard, not a limit.
const MAX_DEPTH: usize = 32;

fn upper_schema(schema: &mut Value, depth: usize) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if depth > MAX_DEPTH {
        return;
    }
    if let Some(Value::String(kind)) = object.get_mut("type") {
        kind.make_ascii_uppercase();
    }
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        for property in properties.values_mut() {
            upper_schema(property, depth + 1);
        }
    }
    if let Some(items) = object.get_mut("items") {
        upper_schema(items, depth + 1);
    }
    for key in ["anyOf", "any_of", "prefixItems", "prefix_items"] {
        if let Some(variants) = object.get_mut(key).and_then(Value::as_array_mut) {
            for variant in variants {
                upper_schema(variant, depth + 1);
            }
        }
    }
}

/// The CLI sends its whole system prompt as one part; parts that are all
/// plain text become one, a line apart. A part carrying anything besides
/// text keeps the list as it is.
fn join_text(parts: &mut Vec<Value>) {
    if parts.len() < 2
        || !parts.iter().all(|part| {
            part.get("text").is_some_and(Value::is_string)
                && part.as_object().is_some_and(|object| object.len() == 1)
        })
    {
        return;
    }
    let text = parts
        .iter()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    *parts = vec![json!({ "text": text })];
}

/// A part that is nothing but blank text.
fn is_empty_text(part: &Value) -> bool {
    part.get("text")
        .and_then(Value::as_str)
        .is_some_and(|text| text.trim().is_empty())
        && part.as_object().is_some_and(|object| object.len() == 1)
}

/// Claude Code's `x-anthropic-billing-header:` system line, matched
/// case-insensitively at the start of a line.
const BILLING_LINE: &str = "x-anthropic-billing-header:";

/// Drop Claude Code's billing line from the system instruction. Code Assist
/// answers every model 429 `RESOURCE_EXHAUSTED` "Resource has been exhausted
/// (e.g. check quota)", whatever quota is left, to a system instruction that
/// carries it (`samples/magpie/internal/gateway/codeassist.go`
/// `agTurnedAway`, #666); the line is Anthropic billing metadata that means
/// nothing to Google. Every other line is sent as written, and a part the
/// line was alone in is dropped rather than sent empty.
fn strip_billing_line(request: &mut Value) {
    let Some(request) = request.as_object_mut() else {
        return;
    };
    for key in ["systemInstruction", "system_instruction"] {
        let Some(parts) = request
            .get_mut(key)
            .and_then(|system| system.get_mut("parts"))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let mut touched = false;
        for part in parts.iter_mut() {
            let Some(text) = part.get("text").and_then(Value::as_str) else {
                continue;
            };
            let is_billing = |line: &str| {
                line.trim_start()
                    .get(..BILLING_LINE.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(BILLING_LINE))
            };
            if !text.split_inclusive('\n').any(is_billing) {
                continue;
            }
            let kept: String = text
                .split_inclusive('\n')
                .filter(|line| !is_billing(line))
                .collect();
            part["text"] = Value::String(kept);
            touched = true;
        }
        if !touched {
            continue;
        }
        parts.retain(|part| !is_empty_text(part));
        if parts.is_empty() {
            request.remove(key);
        }
    }
}
