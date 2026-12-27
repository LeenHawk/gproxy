use super::{items::decode_items, tools};
use crate::generation::{
    Report,
    request::{
        Result,
        controls::{decode_cache_options, json_bytes, set_effort, text},
        fields::{Fields, Path, field},
        history::message,
    },
};
use gyrcora_ir::generation::{
    Context, ContextEdit, Continuation, Field, Format, Input, MultiAgent, OutputConfig, Part,
    PromptTemplate, Reasoning, Role, Sampling, StreamOptions, Truncation,
};
use serde_json::Value;
use std::collections::BTreeMap;

const ENCRYPTED: &str = "reasoning.encrypted_content";
const LOGPROBS: &str = "message.output_text.logprobs";

pub(in crate::generation::request) fn decode(body: Value, report: &mut Report) -> Result<Input> {
    let root = Path::Root;
    let mut body = Fields::new(body, &root)?;
    let instructions = match body.field::<String>("instructions")? {
        Field::Absent => Field::Absent,
        Field::Null => Field::Null,
        Field::Value(value) => Field::Value(vec![message(Role::System, vec![text(value)])]),
    };
    let items = match body.take("input") {
        None => Field::Absent,
        Some(input) => Field::Value(decode_items(input, &root.key("input"), report)?),
    };
    let declared = body.array("tools")?;
    let declared = tools::decode(declared, &root.key("tools"), report)?;
    let tool_choice = match body.take("tool_choice") {
        None => Field::Absent,
        Some(choice) => Field::Value(tools::decode_choice(
            choice,
            &root.key("tool_choice"),
            report,
        )?),
    };

    let mut include: Option<Vec<String>> = body.get("include")?;
    let mut requested = |name: &str| {
        let list = include.as_mut()?;
        let index = list.iter().position(|item| item == name)?;
        list.swap_remove(index);
        Some(true)
    };
    let encrypted = requested(ENCRYPTED);
    let logprobs = requested(LOGPROBS);
    let include = field(include.filter(|list| !list.is_empty()));

    let mut reasoning = decode_reasoning(&mut body, report)?;
    if let Some(encrypted) = encrypted {
        let mut value = match reasoning {
            Field::Value(reasoning) => reasoning,
            Field::Absent | Field::Null => Reasoning::default(),
        };
        value.include_encrypted_content = Field::Value(encrypted);
        reasoning = Field::Value(value);
    }

    let continuation = decode_continuation(&mut body, report)?;
    let context = decode_context(&mut body, report)?;
    let (format, verbosity) = decode_text(&mut body, report)?;
    body.lost(
        &["moderation", "access_programs", "image"],
        "OpenAI-only control",
        report,
    );
    body.ignored(
        &["background_options", "storage_routing"],
        "does not affect the generated content",
        report,
    );
    let multi_agent = match body.take("multi_agent") {
        None => Field::Absent,
        Some(agents) => {
            let at = root.key("multi_agent");
            let mut agents = Fields::new(agents, &at)?;
            let out = MultiAgent {
                enabled: agents.required("enabled")?,
                max_concurrent_subagents: agents.get("max_concurrent_subagents")?,
            };
            agents.finish(report);
            Field::Value(out)
        }
    };
    let stream_options = match body.take("stream_options") {
        None => Field::Absent,
        Some(options) => {
            let at = root.key("stream_options");
            let mut options = Fields::new(options, &at)?;
            let out = StreamOptions {
                include_usage: Field::Absent,
                include_obfuscation: options.field("include_obfuscation")?,
            };
            options.finish(report);
            Field::Value(out)
        }
    };

    let input = Input {
        model: body.get("model")?,
        instructions,
        items,
        multi_agent,
        continuation,
        context,
        sampling: Sampling {
            max_output_tokens: body.field("max_output_tokens")?,
            temperature: body.field("temperature")?,
            top_p: body.field("top_p")?,
            logprobs: field(logprobs),
            top_logprobs: body.field("top_logprobs")?,
            ..Sampling::default()
        },
        reasoning,
        output: OutputConfig {
            format,
            verbosity,
            include,
            ..OutputConfig::default()
        },
        tools: field(Some(declared).filter(|tools| !tools.is_empty())),
        tool_choice,
        parallel_tool_calls: body.field("parallel_tool_calls")?,
        max_tool_calls: body.field("max_tool_calls")?,
        safety: Vec::new(),
        stream: body.field("stream")?,
        stream_options,
        background: body.field("background")?,
        store: body.field("store")?,
        service_tier: body.field("service_tier")?,
        user: body.field("user")?,
        safety_identifier: body.field("safety_identifier")?,
        metadata: body.field("metadata")?,
    };
    body.finish(report);
    Ok(input)
}

fn decode_reasoning(body: &mut Fields<'_>, report: &mut Report) -> Result<Field<Reasoning>> {
    let Some(config) = body.take("reasoning") else {
        return Ok(Field::Absent);
    };
    let at = body.at.key("reasoning");
    let mut config = Fields::new(config, &at)?;
    let mut out = Reasoning::default();
    set_effort(&mut out, config.take("effort"), &at.key("effort"))?;
    let legacy = config.get("generate_summary")?;
    out.summary = field(config.get("summary")?.or(legacy));
    config.lost(
        &[
            "reasoning.mode",
            "reasoning.context",
            "reasoning.experimental",
        ],
        "OpenAI-only reasoning control",
        report,
    );
    config.finish(report);
    Ok(Field::Value(out))
}

fn decode_continuation(body: &mut Fields<'_>, report: &mut Report) -> Result<Field<Continuation>> {
    let conversation = match body.take("conversation") {
        Some(Value::Object(object)) => {
            let at = body.at.key("conversation");
            let mut object = Fields::new(Value::Object(object), &at)?;
            let id = object.required("id")?;
            object.finish(report);
            Some(id)
        }
        Some(Value::String(id)) => Some(id),
        Some(_) => {
            return Err(body
                .at
                .key("conversation")
                .error("expected a conversation ID"));
        }
        None => None,
    };
    let previous = body.get("previous_response_id")?;
    Ok(match (previous, conversation) {
        (Some(_), Some(_)) => {
            return Err(body
                .at
                .key("conversation")
                .error("cannot be combined with previous_response_id"));
        }
        (Some(id), None) => Field::Value(Continuation::PreviousResponse(id)),
        (None, Some(id)) => Field::Value(Continuation::Conversation(id)),
        (None, None) => Field::Absent,
    })
}

fn decode_context(body: &mut Fields<'_>, report: &mut Report) -> Result<Context> {
    let mut edits = Vec::new();
    let parent = body.at.key("context_management");
    for (index, edit) in body.array("context_management")?.into_iter().enumerate() {
        let at = parent.index(index);
        let mut edit = Fields::new(edit, &at)?;
        if edit.required::<String>("type")? == "compaction" {
            edits.push(ContextEdit::Compact {
                threshold_tokens: edit.get("compact_threshold")?,
                instructions: None,
            });
            edit.finish(report);
        } else {
            report.loss("context_management", "unknown context edit");
        }
    }
    let truncation = match body.get::<String>("truncation")?.as_deref() {
        None => Field::Absent,
        Some("auto") => Field::Value(Truncation::Auto),
        Some("disabled") => Field::Value(Truncation::Disabled),
        Some(_) => return Err(body.at.key("truncation").error("unknown truncation mode")),
    };
    let prompt = match body.take("prompt") {
        None => Field::Absent,
        Some(prompt) => {
            let at = body.at.key("prompt");
            let mut prompt = Fields::new(prompt, &at)?;
            let mut variables = BTreeMap::<String, Part>::new();
            if let Some(Value::Object(values)) = prompt.take("variables") {
                let parent = at.key("variables");
                for (name, value) in values {
                    let part = match value {
                        Value::String(value) => text(value),
                        value => super::items::decode_part(value, &parent.key(&name), report)?,
                    };
                    variables.insert(name, part);
                }
            }
            let out = PromptTemplate {
                id: prompt.required("id")?,
                version: prompt.get("version")?,
                variables,
            };
            prompt.finish(report);
            Field::Value(out)
        }
    };
    Ok(Context {
        cache_key: body.field("prompt_cache_key")?,
        cache_retention: body.field("prompt_cache_retention")?,
        cache_control: decode_cache_options(body, report)?,
        truncation,
        edits: field(Some(edits).filter(|edits| !edits.is_empty())),
        prompt,
        ..Context::default()
    })
}

fn decode_text(
    body: &mut Fields<'_>,
    report: &mut Report,
) -> Result<(Field<Format>, Field<String>)> {
    let Some(config) = body.take("text") else {
        return Ok((Field::Absent, Field::Absent));
    };
    let at = body.at.key("text");
    let mut config = Fields::new(config, &at)?;
    let verbosity = config.field("verbosity")?;
    let format = match config.take("format") {
        None => Field::Absent,
        Some(format) => {
            let at = at.key("format");
            let mut format = Fields::new(format, &at)?;
            let kind: String = format.required("type")?;
            let out = match kind.as_str() {
                "text" => Format::Text,
                "json_object" => Format::JsonObject,
                "json_schema" => Format::JsonSchema {
                    name: format.get("name")?,
                    description: format.get("description")?,
                    schema: json_bytes(&format.required::<Value>("schema")?),
                    strict: format.field("strict")?,
                },
                _ => return Err(at.key("type").error("unknown output format")),
            };
            format.finish(report);
            Field::Value(out)
        }
    };
    config.finish(report);
    Ok((format, verbosity))
}
