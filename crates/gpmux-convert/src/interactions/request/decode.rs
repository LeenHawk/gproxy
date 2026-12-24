use crate::{
    Applied as Report,
    generation::request::{
        controls::{CACHE_OFF, json_bytes, set_effort, text},
        fields::{Fields, Path, field},
        history::{Turn, item, message},
        tools::tool_name,
    },
    interactions::{Result, content, steps, tools},
};
use gpmux_ir::generation::{
    AudioConfig, CacheControl, Context, Continuation, Field, Format, ImageConfig, Input, Item,
    ItemBody, Modality, OutputConfig, Reasoning, Role, SafetySetting, Sampling, ToolResult,
};
use serde_json::{Map, Value};

/// What only the service that owns the interaction can do. Leaving any of these out
/// would answer a different request.
const NATIVE: [(&str, &str); 7] = [
    ("agent", "agents only run natively"),
    ("agent_config", "agents only run natively"),
    ("environment", "environments only exist natively"),
    ("webhook_config", "nothing would call the webhook"),
    (
        "previous_interaction_id",
        "the referenced history is held upstream and must be expanded first",
    ),
    ("background", "target has no background interactions"),
    ("store", "a converted interaction cannot be stored"),
];

pub(crate) fn decode(body: Value, report: &mut Report) -> Result<Input> {
    let root = Path::Root;
    let mut body = Fields::new(body, &root)?;
    let store = body.field::<bool>("store")?;
    let background = body.field::<bool>("background")?;
    for (key, reason) in NATIVE {
        let used = match key {
            "store" => matches!(store, Field::Value(true)),
            "background" => matches!(background, Field::Value(true)),
            _ => body.has(key),
        };
        if used {
            return Err(root.key(key).error(reason));
        }
    }
    if !matches!(store, Field::Value(_)) {
        report.loss(
            "store",
            "the interaction is not stored, so its ID cannot be continued",
        );
    }

    let input = body.required("input")?;
    let items = decode_input(input, &root.key("input"), report)?;
    let instructions = match body.get::<String>("system_instruction")? {
        Some(system) => Field::Value(vec![message(Role::System, vec![text(system)])]),
        None => Field::Absent,
    };
    let declared = tools::decode(body.array("tools")?, &root.key("tools"), report)?;
    let safety = decode_safety(body.array("safety_settings")?, &root, report)?;
    let cache_control = match body.take("cache_control") {
        Some(control) if control == "off" || control["mode"] == "off" => {
            Field::Value(CacheControl {
                kind: CACHE_OFF.into(),
                ttl: None,
            })
        }
        _ => Field::Absent,
    };

    let config = body.take("generation_config");
    let config = config.unwrap_or_else(|| Value::Object(Map::new()));
    let at = root.key("generation_config");
    let mut config = Fields::new(config, &at)?;
    let mut output = decode_formats(body.take("response_format"), &root, report)?;
    if let Some(speech) = config.take("structured_speech_config") {
        let at = at.key("structured_speech_config");
        output.audio = Field::Value(decode_speech(speech, output.audio, &at, report)?);
    }
    let reasoning = decode_thinking(&mut config)?;
    let sampling = Sampling {
        max_output_tokens: config.field("max_output_tokens")?,
        temperature: config.field("temperature")?,
        top_p: config.field("top_p")?,
        seed: config.field("seed")?,
        stop: config.field("stop_sequences")?,
        ..Sampling::default()
    };
    let tool_choice = config
        .take("tool_choice")
        .map(|choice| tools::decode_choice(choice, &at.key("tool_choice"), report))
        .transpose()?;
    config.ignored(
        &["generation_config.stream_function_call_arguments"],
        "arguments are streamed as the upstream sends them",
        report,
    );
    config.lost(
        &[
            "generation_config.video_config",
            "generation_config.transcription_config",
        ],
        "Gemini-only generation control",
        report,
    );
    config.finish(report);

    let input = Input {
        model: body.get("model")?,
        instructions,
        items: Field::Value(items),
        multi_agent: Field::Absent,
        continuation: field(
            body.get("continuation_token")?
                .map(Continuation::ContinuationToken),
        ),
        context: Context {
            cache_control,
            ..Context::default()
        },
        sampling,
        reasoning,
        output,
        tools: field(Some(declared).filter(|tools| !tools.is_empty())),
        tool_choice: field(tool_choice),
        parallel_tool_calls: Field::Absent,
        max_tool_calls: Field::Absent,
        safety,
        stream: body.field("stream")?,
        stream_options: Field::Absent,
        background,
        store,
        service_tier: body.field("service_tier")?,
        user: Field::Absent,
        safety_identifier: Field::Absent,
        metadata: body.field("labels")?,
    };
    body.finish(report);
    Ok(input)
}

/// A string, one content block, a list of blocks or a list of steps.
fn decode_input(input: Value, at: &Path<'_>, report: &mut Report) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut turn = Turn::new(&mut items, || Role::User, None);
    let values = match input {
        Value::String(input) => {
            turn.part(text(input));
            Vec::new()
        }
        Value::Array(values) => values,
        value => vec![value],
    };
    let mut steps = Vec::new();
    for (index, value) in values.into_iter().enumerate() {
        match content::is_content(&value) && steps.is_empty() {
            true => turn.part(content::decode(value, &at.index(index), report)?),
            false => steps.push((index, value)),
        }
    }
    turn.close();
    for (index, step) in steps {
        decode_step(step, &at.index(index), &mut items, report)?;
    }
    Ok(items)
}

fn decode_step(
    step: Value,
    at: &Path<'_>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<()> {
    let Some((kind, mut fields)) = steps::decode(step, at, items, report)? else {
        return Ok(());
    };
    let content = |fields: &mut Fields<'_>, report: &mut Report| {
        content::decode_all(fields.array("content")?, &at.key("content"), report)
    };
    match kind.as_str() {
        "user_input" => {
            let parts = content(&mut fields, report)?;
            items.push(item(ItemBody::Message(message(Role::User, parts))));
        }
        "system_input" => {
            let parts = content(&mut fields, report)?;
            if !parts.is_empty() {
                items.push(item(ItemBody::Message(message(Role::Developer, parts))));
            }
            let removed = fields.array("removed_tools")?;
            let removed = tools::removed(removed, &at.key("removed_tools"), report)?;
            if !removed.is_empty() {
                items.push(item(ItemBody::RemoveTools(removed)));
            }
            let added = fields.array("added_tools")?;
            let added = tools::decode(added, &at.key("added_tools"), report)?;
            if !added.is_empty() {
                items.push(item(ItemBody::AddTools(added)));
            }
        }
        "function_result" => {
            let result = fields.take("result").unwrap_or_default();
            let signature = steps::signature(&mut fields)?;
            items.push(item(ItemBody::ToolResult(ToolResult {
                call_id: Some(fields.required("call_id")?),
                tool: fields.get("name")?.map(tool_name),
                is_error: fields.get("is_error")?,
                output: content::decode_result(result, &at.key("result"), report)?,
                signature,
            })));
        }
        "processing_call" | "processing_result" | "tool_search_call" | "tool_search_result" => {
            report.loss("input", "hosted tool history cannot be replayed elsewhere");
            return Ok(());
        }
        _ => return Err(at.key("type").error("unknown step type")),
    }
    fields.finish(report);
    Ok(())
}

fn decode_thinking(config: &mut Fields<'_>) -> Result<Field<Reasoning>> {
    let at = config.at.key("thinking_level");
    let level: Option<String> = config.get("thinking_level")?;
    let summaries: Option<String> = config.get("thinking_summaries")?;
    if level.is_none() && summaries.is_none() {
        return Ok(Field::Absent);
    }
    let mut out = Reasoning {
        include_thoughts: field(summaries.map(|mode| mode != "none")),
        ..Reasoning::default()
    };
    set_effort(
        &mut out,
        level.map(|level| level.to_ascii_lowercase().into()),
        &at,
    )?;
    Ok(Field::Value(out))
}

/// Each entry asks for one kind of output. Text alone is what every target returns.
fn decode_formats(
    formats: Option<Value>,
    root: &Path<'_>,
    report: &mut Report,
) -> Result<OutputConfig> {
    let at = root.key("response_format");
    let formats = match formats {
        None => Vec::new(),
        Some(Value::Array(formats)) => formats,
        Some(format) => vec![format],
    };
    let mut out = OutputConfig::default();
    let mut modalities = Vec::new();
    for (index, format) in formats.into_iter().enumerate() {
        let at = at.index(index);
        let mut format = Fields::new(format, &at)?;
        let kind: String = format.required("type")?;
        let mime: Option<String> = format.get("mime_type")?;
        modalities.push(match kind.as_str() {
            "text" => {
                let schema = format.take("schema");
                out.format = match (mime.as_deref(), schema) {
                    (_, Some(schema)) => Field::Value(Format::JsonSchema {
                        name: None,
                        description: None,
                        schema: json_bytes(&schema),
                        strict: Field::Absent,
                    }),
                    (Some("application/json"), None) => Field::Value(Format::JsonObject),
                    (Some(_), None) => Field::Value(Format::Text),
                    (None, None) => Field::Absent,
                };
                Modality::Text
            }
            "image" => {
                out.image = Field::Value(ImageConfig {
                    size: format.get("image_size")?,
                    aspect_ratio: format.get("aspect_ratio")?,
                    background: format.get("background")?,
                    format: mime,
                    ..ImageConfig::default()
                });
                Modality::Image
            }
            "audio" => {
                out.audio = Field::Value(AudioConfig {
                    format: mime,
                    sample_rate_hz: format.get("sample_rate")?,
                    bit_rate: format.get("bit_rate")?,
                    ..silent()
                });
                Modality::Audio
            }
            "video" => {
                format.lost(
                    &[
                        "response_format.duration",
                        "response_format.aspect_ratio",
                        "response_format.resolution",
                    ],
                    "Gemini-only video setting",
                    report,
                );
                Modality::Video
            }
            _ => return Err(at.key("type").error("unknown output format")),
        });
        format.lost(
            &["response_format.delivery"],
            "generated media is returned the way the target does",
            report,
        );
        format.finish(report);
    }
    if modalities.iter().any(|kind| *kind != Modality::Text) {
        out.modalities = Field::Value(modalities);
    }
    Ok(out)
}

fn silent() -> AudioConfig {
    AudioConfig {
        voice: None,
        speakers: Default::default(),
        language: None,
        format: None,
        sample_rate_hz: None,
        bit_rate: None,
    }
}

fn decode_speech(
    speech: Value,
    audio: Field<AudioConfig>,
    at: &Path<'_>,
    report: &mut Report,
) -> Result<AudioConfig> {
    let mut out = match audio {
        Field::Value(audio) => audio,
        _ => silent(),
    };
    let speakers = match speech {
        Value::Array(speakers) => speakers,
        speech => {
            let mut speech = Fields::new(speech, at)?;
            speech.lost(
                &["generation_config.structured_speech_config.text_normalization"],
                "Gemini-only speech setting",
                report,
            );
            let speakers = speech.array("speakers")?;
            speech.finish(report);
            speakers
        }
    };
    for (index, speaker) in speakers.into_iter().enumerate() {
        let at = at.index(index);
        let mut speaker = Fields::new(speaker, &at)?;
        let voice: Option<String> = speaker.get("voice")?;
        out.language = out.language.or(speaker.get("language")?);
        match speaker.get("speaker")? {
            Some(name) => out.speakers.extend(voice.map(|voice| (name, voice))),
            None => out.voice = out.voice.or(voice),
        }
        speaker.finish(report);
    }
    Ok(out)
}

fn decode_safety(
    settings: Vec<Value>,
    root: &Path<'_>,
    report: &mut Report,
) -> Result<Vec<SafetySetting>> {
    let parent = root.key("safety_settings");
    let mut out = Vec::new();
    for (index, setting) in settings.into_iter().enumerate() {
        let at = parent.index(index);
        let mut setting = Fields::new(setting, &at)?;
        let category: String = setting.required("type")?;
        let threshold: String = setting.required("threshold")?;
        setting.lost(
            &["safety_settings.method"],
            "other operations have no blocking method",
            report,
        );
        setting.finish(report);
        out.push(SafetySetting {
            category: format!("HARM_CATEGORY_{}", category.to_ascii_uppercase()),
            threshold: threshold.to_ascii_uppercase(),
        });
    }
    Ok(out)
}
