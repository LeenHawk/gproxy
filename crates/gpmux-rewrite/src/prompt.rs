//! Edits of the system prompt and of prompt caching, in each format that has them.
use crate::{CacheBreakpoint, CacheTarget, SystemText, TextPosition};
use serde_json::{Map, Value, json};

/// Upstreams refuse more in one request.
const MAX_BREAKPOINTS: usize = 4;

pub(super) fn system_text(body: &mut Value, dialect: Option<&str>, edit: &SystemText) -> bool {
    let Some(root) = body.as_object_mut() else {
        return false;
    };
    let text = edit.text.as_str();
    match dialect {
        Some("claude") => add_text(root.entry("system").or_insert(Value::Null), edit),
        Some("openai_responses") => {
            add_text(root.entry("instructions").or_insert(Value::Null), edit)
        }
        Some("openai_chat") => {
            let Some(Value::Array(messages)) = root.get_mut("messages") else {
                return false;
            };
            let index = match edit.position {
                TextPosition::Prepend => 0,
                TextPosition::Append => messages
                    .iter()
                    .take_while(|message| message["role"] == "system")
                    .count(),
            };
            messages.insert(index, json!({"role": "system", "content": text}));
            true
        }
        Some("gemini") => {
            let system = root
                .entry("systemInstruction")
                .or_insert_with(|| json!({"parts": []}));
            let Some(system) = system.as_object_mut() else {
                return false;
            };
            let parts = system.entry("parts").or_insert_with(|| json!([]));
            let Some(parts) = parts.as_array_mut() else {
                return false;
            };
            add_part(parts, json!({"text": text}), edit.position);
            true
        }
        _ => false,
    }
}

fn add_text(value: &mut Value, SystemText { text, position }: &SystemText) -> bool {
    match value {
        Value::Null => *value = text.as_str().into(),
        Value::String(current) => {
            *current = match position {
                TextPosition::Prepend => format!("{text} {current}"),
                TextPosition::Append => format!("{current}\n\n{text}"),
            }
        }
        Value::Array(parts) => add_part(parts, json!({"type": "text", "text": text}), *position),
        _ => return false,
    }
    true
}

fn add_part(parts: &mut Vec<Value>, part: Value, position: TextPosition) {
    match position {
        TextPosition::Prepend => parts.insert(0, part),
        TextPosition::Append => parts.push(part),
    }
}

impl CacheBreakpoint {
    pub(super) fn is_valid(&self) -> bool {
        self.index != Some(0)
            && self
                .ttl
                .as_deref()
                .is_none_or(|ttl| ["5m", "1h", "30m", "12h"].contains(&ttl))
    }

    fn fits(&self, lifetimes: [&str; 2]) -> bool {
        self.ttl
            .as_deref()
            .is_none_or(|ttl| lifetimes.contains(&ttl))
    }

    fn select<T>(&self, mut places: Vec<T>) -> Option<T> {
        let index = self.index.unwrap_or(-1);
        let distance = usize::try_from(index.unsigned_abs()).ok()?;
        let position = if index > 0 {
            distance.checked_sub(1)
        } else {
            places.len().checked_sub(distance)
        }?;
        (position < places.len()).then(|| places.swap_remove(position))
    }
}

pub(super) fn cache_breakpoint(
    body: &mut Value,
    dialect: Option<&str>,
    edit: &CacheBreakpoint,
) -> bool {
    let chat = dialect == Some("openai_chat");
    match dialect {
        Some("claude") if edit.fits(["5m", "1h"]) => claude(body, edit),
        Some("openai_chat" | "openai_responses") if edit.fits(["30m", "12h"]) => {
            if edit.target == CacheTarget::Global {
                return openai_options(body, edit);
            }
            openai_markers(body) < MAX_BREAKPOINTS && openai(body, edit, chat)
        }
        _ => false,
    }
}

fn claude(body: &mut Value, edit: &CacheBreakpoint) -> bool {
    let Some(root) = body.as_object_mut() else {
        return false;
    };
    if let Some(system) = root.get_mut("system") {
        as_blocks(system);
    }
    for message in root
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(content) = message.get_mut("content") {
            as_blocks(content);
        }
    }
    let marked = |value: &Value| usize::from(value.get("cache_control").is_some());
    let list = |value: Option<&Value>| -> usize {
        let items = value.and_then(Value::as_array).into_iter().flatten();
        items.map(marked).sum()
    };
    let messages = root.get("messages").and_then(Value::as_array);
    let count = usize::from(root.contains_key("cache_control"))
        + list(root.get("tools"))
        + list(root.get("system"))
        + messages
            .into_iter()
            .flatten()
            .map(|message| list(message.get("content")))
            .sum::<usize>();
    if count >= MAX_BREAKPOINTS {
        return false;
    }
    let place = match edit.target {
        CacheTarget::Global => Some(root),
        CacheTarget::Tools => edit.select(objects(root.get_mut("tools")).collect()),
        CacheTarget::System => edit.select(
            objects(root.get_mut("system"))
                .filter(|block| cacheable(block))
                .collect(),
        ),
        CacheTarget::Message => {
            let messages = root.get_mut("messages").and_then(Value::as_array_mut);
            let blocks = messages.into_iter().flatten().flat_map(|message| {
                let user = message["role"] == "user";
                objects(message.get_mut("content")).filter(move |block| {
                    let media = block
                        .get("type")
                        .is_some_and(|kind| kind == "image" || kind == "document");
                    cacheable(block) && (user || !media)
                })
            });
            edit.select(blocks.collect())
        }
    };
    let Some(place) = place.filter(|place| !place.contains_key("cache_control")) else {
        return false;
    };
    let mut marker = json!({"type": "ephemeral"});
    if let Some(ttl) = &edit.ttl {
        marker["ttl"] = ttl.as_str().into();
    }
    place.insert("cache_control".into(), marker);
    true
}

fn objects(list: Option<&mut Value>) -> impl Iterator<Item = &mut Map<String, Value>> {
    list.and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
}

/// Only a block can carry a marker.
fn as_blocks(content: &mut Value) {
    let block = |text: &mut String| json!({"type": "text", "text": std::mem::take(text)});
    match content {
        Value::String(text) => *content = Value::Array(vec![block(text)]),
        Value::Object(_) => *content = Value::Array(vec![content.take()]),
        Value::Array(items) => {
            for item in items {
                if let Value::String(text) = item {
                    *item = block(text);
                }
            }
        }
        _ => {}
    }
}

fn cacheable(block: &Map<String, Value>) -> bool {
    match block.get("type").and_then(Value::as_str) {
        Some(
            "thinking"
            | "redacted_thinking"
            | "citation"
            | "citations"
            | "char_location"
            | "page_location"
            | "content_block_location",
        ) => false,
        Some("text") => has_text(block.get("text")),
        _ => true,
    }
}

fn has_text(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

fn openai_options(body: &mut Value, edit: &CacheBreakpoint) -> bool {
    let Some(root) = body.as_object_mut() else {
        return false;
    };
    let options = root
        .entry("prompt_cache_options")
        .or_insert_with(|| json!({}));
    let Some(options) = options.as_object_mut() else {
        return false;
    };
    options.entry("mode").or_insert_with(|| "implicit".into());
    if edit.ttl.as_deref() == Some("30m") {
        options.insert("ttl".into(), "30m".into());
    }
    true
}

fn openai_markers(value: &Value) -> usize {
    match value {
        Value::Object(fields) => {
            usize::from(fields.contains_key("prompt_cache_breakpoint"))
                + fields.values().map(openai_markers).sum::<usize>()
        }
        Value::Array(items) => items.iter().map(openai_markers).sum(),
        _ => 0,
    }
}

enum Place<'a> {
    /// Instructions are plain text. An empty message after them carries the marker.
    Instructions,
    Input,
    /// The whole content of a message, and the type its text gets as a part.
    Content(&'a mut Value, &'static str),
    Part(&'a mut Map<String, Value>),
}

fn openai(body: &mut Value, edit: &CacheBreakpoint, chat: bool) -> bool {
    let Some(root) = body.as_object_mut() else {
        return false;
    };
    let system = edit.target == CacheTarget::System;
    let mut places = Vec::new();
    if !chat && system && has_text(root.get("instructions")) {
        places.push(Place::Instructions);
    }
    match root.get_mut(if chat { "messages" } else { "input" }) {
        Some(Value::String(text)) if !chat && !system && !text.trim().is_empty() => {
            places.push(Place::Input);
        }
        Some(Value::Array(items)) if edit.target != CacheTarget::Tools => {
            for item in items {
                let role = item.get("role").and_then(Value::as_str);
                let kind = match role {
                    _ if system && !matches!(role, Some("system" | "developer")) => continue,
                    Some("function") if chat => continue,
                    None if !chat => continue,
                    _ if chat => "text",
                    Some("assistant") => "output_text",
                    _ => "input_text",
                };
                match item.get_mut("content") {
                    Some(content) if has_text(Some(content)) => {
                        places.push(Place::Content(content, kind));
                    }
                    content => places.extend(
                        objects(content)
                            .filter(|part| cacheable_part(part, chat))
                            .map(Place::Part),
                    ),
                }
            }
        }
        _ => {}
    }
    let mut marker = json!({"mode": "explicit"});
    if let Some(ttl) = &edit.ttl {
        marker["ttl"] = ttl.as_str().into();
    }
    match edit.select(places) {
        None => false,
        Some(Place::Part(part)) => {
            if part.contains_key("prompt_cache_breakpoint") {
                return false;
            }
            part.insert("prompt_cache_breakpoint".into(), marker);
            true
        }
        Some(Place::Content(content, kind)) => {
            let text = content.take();
            *content = json!([{"type": kind, "text": text, "prompt_cache_breakpoint": marker}]);
            true
        }
        Some(Place::Input) => {
            let text = root["input"].take();
            root["input"] = json!([message("user", text, Some(marker))]);
            true
        }
        Some(Place::Instructions) => {
            let input = root.entry("input").or_insert(Value::Null);
            let mut items = match input.take() {
                Value::Null => Vec::new(),
                text @ Value::String(_) => vec![message("user", text, None)],
                Value::Array(items) => items,
                other => {
                    *input = other;
                    return false;
                }
            };
            items.insert(0, message("developer", " ".into(), Some(marker)));
            *input = items.into();
            true
        }
    }
}

fn message(role: &str, text: Value, marker: Option<Value>) -> Value {
    let mut part = json!({"type": "input_text", "text": text});
    if let Some(marker) = marker {
        part["prompt_cache_breakpoint"] = marker;
    }
    json!({"type": "message", "role": role, "content": [part]})
}

fn cacheable_part(part: &Map<String, Value>, chat: bool) -> bool {
    match (part.get("type").and_then(Value::as_str), chat) {
        (Some("text"), true) | (Some("input_text" | "output_text"), false) => {
            has_text(part.get("text"))
        }
        (Some("refusal"), _) => has_text(part.get("refusal")),
        (Some("image_url" | "input_audio" | "file"), true)
        | (Some("input_image" | "input_file"), false) => true,
        _ => false,
    }
}
