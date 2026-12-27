use super::{parts::decode_content, tools};
use crate::generation::{
    Report,
    request::{
        Result,
        controls::{CACHE_OFF, json_bytes, set_effort},
        fields::{Fields, Path, field},
        history::message,
        schema,
    },
};
use gyrcora_ir::generation::{
    AudioConfig, CacheControl, Context, Continuation, Field, Format, ImageConfig, Input, ItemBody,
    Modality, OutputConfig, Part, Reasoning, Role, SafetySetting, Sampling, ThinkingBudget,
    ThinkingMode,
};
use serde_json::Value;

pub(in crate::generation::request) fn decode(body: Value, report: &mut Report) -> Result<Input> {
    let root = Path::Root;
    let mut body = Fields::camel(body, &root)?;

    let mut items = Vec::new();
    let at = root.key("contents");
    for (index, content) in body.array("contents")?.into_iter().enumerate() {
        decode_content(content, None, &at.index(index), &mut items, report)?;
    }
    let instructions = match body.take("systemInstruction") {
        None => Field::Absent,
        Some(system) => {
            let at = root.key("systemInstruction");
            // Some clients send the text without the surrounding content object.
            let system = match system {
                Value::String(text) => serde_json::json!({ "parts": [{ "text": text }] }),
                system => system,
            };
            let mut parsed = Vec::new();
            decode_content(system, Some(Role::System), &at, &mut parsed, report)?;
            let parts: Vec<Part> = parsed
                .into_iter()
                .flat_map(|item| match item.body {
                    ItemBody::Message(message) => message.content,
                    _ => Vec::new(),
                })
                .collect();
            Field::Value(vec![message(Role::System, parts)])
        }
    };

    let calling = match body.take("toolConfig") {
        None => tools::Calling::default(),
        Some(config) => tools::decode_choice(config, &root.key("toolConfig"), report)?,
    };
    let declared = body.array("tools")?;
    let declared = tools::decode(declared, &calling, &root.key("tools"), report)?;
    let mut safety = Vec::new();
    let parent = root.key("safetySettings");
    for (index, setting) in body.array("safetySettings")?.into_iter().enumerate() {
        let at = parent.index(index);
        let mut setting = Fields::camel(setting, &at)?;
        safety.push(SafetySetting {
            category: setting.required("category")?,
            threshold: setting.required("threshold")?,
        });
        setting.finish(report);
    }
    let cache_control = match body.take("cacheControl") {
        Some(control) if control.get("mode").is_some_and(|mode| mode == "OFF") => {
            Field::Value(CacheControl {
                kind: CACHE_OFF.into(),
                ttl: None,
            })
        }
        _ => Field::Absent,
    };

    let config = body
        .take("generationConfig")
        .unwrap_or_else(|| Value::Object(Default::default()));
    let at = root.key("generationConfig");
    let mut config = Fields::camel(config, &at)?;
    let reasoning = decode_thinking(&mut config, report)?;
    let output = decode_output(&mut config, report)?;
    let sampling = Sampling {
        candidates: config.field("candidateCount")?,
        max_output_tokens: config.field("maxOutputTokens")?,
        max_completion_tokens: Field::Absent,
        temperature: config.field("temperature")?,
        top_p: config.field("topP")?,
        // Gemini clients also write this integer as 40.0.
        top_k: field(config.get::<f64>("topK")?.map(|value| value as u64)),
        seed: config.field("seed")?,
        stop: config.field("stopSequences")?,
        frequency_penalty: config.field("frequencyPenalty")?,
        presence_penalty: config.field("presencePenalty")?,
        logit_bias: Field::Absent,
        logprobs: config.field("responseLogprobs")?,
        top_logprobs: config.field("logprobs")?,
    };
    config.lost(
        &[
            "generationConfig.mediaResolution",
            "generationConfig.enableEnhancedCivicAnswers",
            "generationConfig.enableAffectiveDialog",
            "generationConfig.translationConfig",
            "generationConfig.audioTranscriptionConfig",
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
            body.get("continuationToken")?
                .map(Continuation::ContinuationToken),
        ),
        context: Context {
            cached_content: body.field("cachedContent")?,
            cache_control,
            ..Context::default()
        },
        sampling,
        reasoning,
        output,
        tools: field(Some(declared).filter(|tools| !tools.is_empty())),
        tool_choice: calling.choice,
        parallel_tool_calls: Field::Absent,
        max_tool_calls: Field::Absent,
        safety,
        stream: body.field("stream")?,
        stream_options: Field::Absent,
        background: Field::Absent,
        store: body.field("store")?,
        service_tier: body.field("serviceTier")?,
        user: Field::Absent,
        safety_identifier: Field::Absent,
        metadata: body.field("labels")?,
    };
    body.finish(report);
    Ok(input)
}

fn decode_thinking(config: &mut Fields<'_>, report: &mut Report) -> Result<Field<Reasoning>> {
    let Some(thinking) = config.take("thinkingConfig") else {
        return Ok(Field::Absent);
    };
    let at = config.at.key("thinkingConfig");
    let mut thinking = Fields::camel(thinking, &at)?;
    let mut out = Reasoning {
        include_thoughts: thinking.field("includeThoughts")?,
        ..Reasoning::default()
    };
    match thinking.get::<i64>("thinkingBudget")? {
        None => {}
        Some(0) => out.mode = Field::Value(ThinkingMode::Disabled),
        Some(-1) => {
            out.mode = Field::Value(ThinkingMode::Adaptive);
            out.budget = Field::Value(ThinkingBudget::Dynamic);
        }
        Some(budget) => {
            let budget = u64::try_from(budget)
                .map_err(|_| at.key("thinkingBudget").error("invalid thinking budget"))?;
            out.mode = Field::Value(ThinkingMode::Enabled);
            out.budget = Field::Value(ThinkingBudget::Tokens(budget));
        }
    }
    if let Some(level) = thinking.get::<String>("thinkingLevel")? {
        let level = level.to_ascii_lowercase();
        if level != "thinking_level_unspecified" {
            set_effort(&mut out, Some(level.into()), &at.key("thinkingLevel"))?;
        }
    }
    thinking.finish(report);
    Ok(Field::Value(out))
}

fn decode_output(config: &mut Fields<'_>, report: &mut Report) -> Result<OutputConfig> {
    let at = config.at;
    let mut out = OutputConfig::default();
    if let Some(modalities) = config.get::<Vec<String>>("responseModalities")? {
        let modalities: Vec<_> = modalities
            .iter()
            .filter_map(|modality| match modality.to_ascii_uppercase().as_str() {
                "TEXT" => Some(Modality::Text),
                "IMAGE" => Some(Modality::Image),
                "AUDIO" => Some(Modality::Audio),
                "VIDEO" => Some(Modality::Video),
                "DOCUMENT" => Some(Modality::Document),
                _ => None,
            })
            .collect();
        out.modalities = Field::Value(modalities);
    }

    let mut mime: Option<String> = config.get("responseMimeType")?;
    let mut schema = match config.take("responseSchema") {
        Some(schema) => Some(schema::from_gemini(
            schema,
            true,
            &at.key("responseSchema"),
            report,
        )?),
        None => None,
    };
    let internal = config.take("_responseJsonSchema");
    schema = schema.or(config.take("responseJsonSchema")).or(internal);
    // The newer grouping of the same settings.
    if let Some(format) = config.take("responseFormat") {
        let at = at.key("responseFormat");
        let mut format = Fields::camel(format, &at)?;
        if let Some(text) = format.take("text") {
            let at = at.key("text");
            let mut text = Fields::camel(text, &at)?;
            mime = match text.get::<String>("mimeType")?.as_deref() {
                Some("APPLICATION_JSON") => Some("application/json".into()),
                Some("TEXT_PLAIN") => Some("text/plain".into()),
                _ => mime,
            };
            schema = text.take("schema").or(schema);
            text.finish(report);
        }
        format.lost(
            &[
                "generationConfig.responseFormat.audio",
                "generationConfig.responseFormat.image",
            ],
            "Gemini-only media output format",
            report,
        );
        format.finish(report);
    }
    out.format = match (mime.as_deref(), schema) {
        (mime, Some(schema)) => {
            // `text/x.enum` answers with one bare enum value.
            if let Some(mime) = mime.filter(|mime| *mime != "application/json") {
                out.mime_type = Field::Value(mime.into());
            }
            Field::Value(Format::JsonSchema {
                name: None,
                description: None,
                schema: json_bytes(&schema),
                // Gemini always enforces the schema.
                strict: Field::Value(true),
            })
        }
        (Some("application/json"), None) => Field::Value(Format::JsonObject),
        (Some("text/plain"), None) => Field::Value(Format::Text),
        (Some(mime), None) => {
            out.mime_type = Field::Value(mime.into());
            Field::Absent
        }
        (None, None) => Field::Absent,
    };

    if let Some(speech) = config.take("speechConfig") {
        let at = at.key("speechConfig");
        out.audio = Field::Value(decode_speech(speech, &at, report)?);
    }
    if let Some(image) = config.take("imageConfig") {
        let at = at.key("imageConfig");
        let mut image = Fields::camel(image, &at)?;
        out.image = Field::Value(ImageConfig {
            size: image.get("imageSize")?,
            aspect_ratio: image.get("aspectRatio")?,
            background: image.get("background")?,
            ..ImageConfig::default()
        });
        image.lost(
            &["generationConfig.imageConfig.task"],
            "Gemini-only image task",
            report,
        );
        image.finish(report);
    }
    Ok(out)
}

fn decode_speech(value: Value, at: &Path<'_>, report: &mut Report) -> Result<AudioConfig> {
    let mut speech = Fields::camel(value, at)?;
    let voice = |config: Value, at: &Path<'_>, report: &mut Report| -> Result<Option<String>> {
        let mut config = Fields::camel(config, at)?;
        let name = config.get("voice")?;
        let Some(prebuilt) = config.take("prebuiltVoiceConfig") else {
            config.finish(report);
            return Ok(name);
        };
        let at = at.key("prebuiltVoiceConfig");
        let mut prebuilt = Fields::camel(prebuilt, &at)?;
        let prebuilt_name = prebuilt.get("voiceName")?;
        prebuilt.finish(report);
        config.finish(report);
        Ok(prebuilt_name.or(name))
    };
    let mut out = AudioConfig {
        voice: None,
        speakers: Default::default(),
        language: speech.get("languageCode")?,
        format: None,
        sample_rate_hz: None,
        bit_rate: None,
    };
    if let Some(config) = speech.take("voiceConfig") {
        out.voice = voice(config, &at.key("voiceConfig"), report)?;
    }
    if let Some(speakers) = speech.take("multiSpeakerVoiceConfig") {
        let at = at.key("multiSpeakerVoiceConfig");
        let mut speakers = Fields::camel(speakers, &at)?;
        let parent = at.key("speakerVoiceConfigs");
        for (index, speaker) in speakers
            .array("speakerVoiceConfigs")?
            .into_iter()
            .enumerate()
        {
            let at = parent.index(index);
            let mut speaker = Fields::camel(speaker, &at)?;
            let name: String = speaker.required("speaker")?;
            if let Some(config) = speaker.take("voiceConfig")
                && let Some(voice) = voice(config, &at.key("voiceConfig"), report)?
            {
                out.speakers.insert(name, voice);
            }
            speaker.finish(report);
        }
        speakers.finish(report);
    }
    speech.lost(
        &["generationConfig.speechConfig.textNormalization"],
        "Gemini-only speech setting",
        report,
    );
    speech.finish(report);
    Ok(out)
}
