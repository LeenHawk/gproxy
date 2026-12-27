//! The first Gemini message as a Realtime session.
//!
//! Fixed losses: sampling, thinking, media resolution, speech language, turn
//! coverage, detection sensitivity, context compression, safety settings,
//! proactivity, affective dialog, labels and resumption handles for later.
//! Realtime has no fields for them.
use super::super::{Models, openai_voice};
use crate::{ConversionError, family::error};
use gyrcora_protocol::gemini::{
    FunctionDeclaration, Tool,
    content::Modality,
    live::{
        ActivityHandling, AudioTranscriptionConfig, BidiGenerateContentSetup as Setup, LiveContent,
        LiveGenerationConfig, LiveSpeechConfig, RealtimeInputConfig,
    },
};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, ConversionError>;

/// Realtime needs a named model to transcribe input. The engine authorizes and
/// bills it as a helper of the session.
const TRANSCRIPTION_MODEL: &str = "gpt-4o-mini-transcribe";
/// A response cannot be longer. Greater limits have no effect.
const MAX_OUTPUT_TOKENS: i64 = 4096;

#[derive(Clone, Copy)]
pub(super) struct Settings {
    /// The client marks the turns itself.
    pub manual: bool,
    pub interrupts: bool,
    pub transcripts: bool,
}

pub(super) fn convert(setup: Setup, models: &Models) -> Result<(Settings, Value)> {
    models.check(&setup.model)?;
    if setup.session_resumption.and_then(|s| s.handle).is_some() {
        return Err(unsupported("setup.sessionResumption.handle"));
    }
    if setup.avatar_config.is_some() {
        return Err(unsupported("setup.avatarConfig"));
    }
    let pcm = json!({ "type": "audio/pcm", "rate": 24000 });
    let mut session = json!({
        "type": "realtime",
        "output_modalities": ["audio"],
        "audio": { "input": { "format": pcm }, "output": { "format": pcm } },
    });
    if let Some(generation) = setup.generation_config {
        generate(generation, &mut session)?;
    }
    if let Some(instruction) = setup.system_instruction {
        session["instructions"] = text(instruction)?.into();
    }
    let mut functions = Vec::new();
    for tool in setup.tools.into_iter().flatten() {
        functions.extend(tools(tool)?);
    }
    if !functions.is_empty() {
        session["tools"] = functions.into();
    }
    let input = &mut session["audio"]["input"];
    if let Some(config) = setup.input_audio_transcription {
        input["transcription"] = transcription(config);
    }
    let (settings, detection) = activity(setup.realtime_input_config);
    input["turn_detection"] = detection;
    let settings = Settings {
        transcripts: setup.output_audio_transcription.is_some(),
        ..settings
    };
    Ok((settings, session))
}

fn unsupported(field: &str) -> ConversionError {
    error(field, "not available for the selected upstream")
}

fn generate(config: LiveGenerationConfig, session: &mut Value) -> Result<()> {
    let modality = match config.response_modalities.as_deref() {
        None | Some([] | [Modality::Audio]) => "audio",
        Some([Modality::Text]) => "text",
        Some(_) => return Err(unsupported("setup.generationConfig.responseModalities")),
    };
    session["output_modalities"] = json!([modality]);
    if config.translation_config.is_some() {
        return Err(unsupported("setup.generationConfig.translationConfig"));
    }
    let schema = config.response_schema.is_some()
        || config.response_json_schema.is_some()
        || config.response_json_schema_internal.is_some()
        || config.response_format.is_some();
    if schema {
        return Err(unsupported("setup.generationConfig.responseSchema"));
    }
    if let Some(max) = config.max_output_tokens {
        session["max_output_tokens"] = if max > MAX_OUTPUT_TOKENS {
            "inf".into()
        } else {
            max.into()
        };
    }
    if let Some(name) = config.speech_config.map(voice).transpose()?.flatten() {
        session["audio"]["output"]["voice"] = name.into();
    }
    Ok(())
}

fn voice(speech: LiveSpeechConfig) -> Result<Option<String>> {
    if speech.multi_speaker_voice_config.is_some() {
        return Err(unsupported(
            "setup.generationConfig.speechConfig.multiSpeakerVoiceConfig",
        ));
    }
    let Some(config) = speech.voice_config else {
        return Ok(None);
    };
    if config.replicated_voice_config.is_some() {
        return Err(unsupported(
            "setup.generationConfig.speechConfig.voiceConfig",
        ));
    }
    let name = config.prebuilt_voice_config.and_then(|v| v.voice_name);
    Ok(name.or(config.voice).filter(|name| openai_voice(name)))
}

fn text(instruction: LiveContent) -> Result<String> {
    let texts: Option<Vec<String>> = instruction
        .parts
        .into_iter()
        .flatten()
        .map(|part| part.text)
        .collect();
    texts
        .map(|texts| texts.join("\n"))
        .ok_or_else(|| error("setup.systemInstruction", "only text is supported"))
}

fn tools(tool: Tool) -> Result<Vec<Value>> {
    let Tool {
        function_declarations,
        ..
    } = tool.clone();
    // Any other kind is a tool that only Google can run.
    let rest = Tool {
        function_declarations: None,
        ..tool
    };
    if rest != (Tool { .. }) {
        return Err(error(
            "setup.tools",
            "only function declarations are supported",
        ));
    }
    let functions = function_declarations.unwrap_or_default();
    functions.into_iter().map(function).collect()
}

fn function(declaration: FunctionDeclaration) -> Result<Value> {
    let parameters = match (declaration.parameters_json_schema, declaration.parameters) {
        (Some(schema), _) => schema,
        (None, Some(schema)) => {
            let schema = serde_json::to_value(schema);
            json_schema(schema.map_err(|_| error("setup.tools.parameters", "invalid schema"))?)
        }
        (None, None) => json!({ "type": "object", "properties": {} }),
    };
    Ok(json!({
        "type": "function",
        "name": declaration.name,
        "description": declaration.description,
        "parameters": parameters,
    }))
}

/// Gemini schemas name types in upper case, write integers as strings and have
/// a flag for null.
fn json_schema(schema: Value) -> Value {
    let Value::Object(fields) = schema else {
        return schema;
    };
    let nullable = fields.get("nullable") == Some(&Value::Bool(true));
    fields
        .into_iter()
        .filter(|(key, _)| !matches!(key.as_str(), "nullable" | "propertyOrdering" | "example"))
        .map(|(key, value)| {
            let value = match (key.as_str(), value) {
                ("type", Value::String(kind)) => {
                    let kind = kind.to_ascii_lowercase();
                    if nullable {
                        json!([kind, "null"])
                    } else {
                        kind.into()
                    }
                }
                ("enum", Value::Array(mut values)) if nullable => {
                    values.push(Value::Null);
                    values.into()
                }
                (
                    "minItems" | "maxItems" | "minLength" | "maxLength" | "minProperties"
                    | "maxProperties",
                    Value::String(number),
                ) => number.parse::<u64>().map_or(Value::Null, Value::from),
                ("properties", Value::Object(properties)) => properties
                    .into_iter()
                    .map(|(name, schema)| (name, json_schema(schema)))
                    .collect(),
                ("items", schema) => json_schema(schema),
                ("anyOf", Value::Array(schemas)) => schemas.into_iter().map(json_schema).collect(),
                (_, value) => value,
            };
            (key, value)
        })
        .collect()
}

fn transcription(config: AudioTranscriptionConfig) -> Value {
    let hints = config.language_hints.and_then(|hints| hints.language_codes);
    let mut transcription = json!({ "model": TRANSCRIPTION_MODEL });
    // Realtime takes one language, without its region.
    if let Some([language]) = hints.or(config.language_codes).as_deref() {
        let language = language.split('-').next().unwrap_or_default();
        transcription["language"] = language.into();
    }
    transcription
}

fn activity(config: Option<RealtimeInputConfig>) -> (Settings, Value) {
    let (detection, handling) = config.map_or((None, None), |c| {
        (c.automatic_activity_detection, c.activity_handling)
    });
    let interrupts = handling != Some(ActivityHandling::NoInterruption);
    let settings = Settings {
        manual: detection.as_ref().is_some_and(|d| d.disabled == Some(true)),
        interrupts,
        transcripts: false,
    };
    if settings.manual {
        return (settings, Value::Null);
    }
    let mut vad = json!({
        "type": "server_vad", "create_response": true, "interrupt_response": interrupts,
    });
    if let Some(detection) = detection {
        if let Some(padding) = detection.prefix_padding_ms {
            vad["prefix_padding_ms"] = padding.into();
        }
        if let Some(silence) = detection.silence_duration_ms {
            vad["silence_duration_ms"] = silence.into();
        }
    }
    (settings, vad)
}
