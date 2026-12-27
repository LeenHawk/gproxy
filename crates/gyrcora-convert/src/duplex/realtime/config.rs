//! `session.update` and the setup it leads to.
//!
//! Fixed losses: VAD threshold and semantic eagerness, noise reduction, speed,
//! truncation, tracing, reasoning effort and the transcription model. None of
//! them is echoed in the session object. Settings that would change the course
//! of the conversation are refused.
use super::super::{
    data_url, openai_voice,
    pcm::{Encoding, Format, PCM_24K, Transcoder},
};
use crate::{ConversionError, family::error};
use gyrcora_protocol::openai::realtime::{
    RealtimeAudioConfigOutputVoice as Voice, RealtimeAudioFormats as WireFormat,
    RealtimeAudioInputTurnDetection as TurnDetection, RealtimeSessionCreateRequest,
    RealtimeSessionCreateRequestMaxOutputTokens as MaxTokens,
    RealtimeSessionCreateRequestOutputModalitiesItem as Modality, RealtimeToolChoiceConfig,
    RealtimeToolsConfig, RealtimeToolsConfigUnion, ToolChoiceOptions,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

type Result<T> = std::result::Result<T, ConversionError>;

pub(super) fn initial(model: &str) -> Value {
    let format = json!({ "type": "audio/pcm", "rate": 24000 });
    let detection =
        json!({ "type": "server_vad", "create_response": true, "interrupt_response": true });
    json!({
        "type": "realtime",
        "object": "realtime.session",
        "id": crate::family::id("sess_"),
        "model": model,
        "output_modalities": ["audio"],
        "instructions": "",
        "tools": [],
        "tool_choice": "auto",
        "max_output_tokens": "inf",
        "audio": {
            "input": { "format": format, "transcription": null, "turn_detection": detection },
            "output": { "format": format },
        },
    })
}

/// Apply the fields that Gemini can honor. Null restores a default.
pub(super) fn merge(object: &mut Value, patch: &Map<String, Value>, model: &str) {
    const SESSION: [&str; 5] = [
        "output_modalities",
        "instructions",
        "tools",
        "tool_choice",
        "max_output_tokens",
    ];
    let default = initial(model);
    let mut apply = |path: &str, patch: &Value, keys: &[&str]| {
        for key in keys {
            let Some(value) = patch.get(key) else {
                continue;
            };
            let Some(Value::Object(fields)) = object.pointer_mut(path) else {
                continue;
            };
            // Turn detection and transcription are switched off by null.
            let keep = !value.is_null() || matches!(*key, "turn_detection" | "transcription");
            match keep
                .then_some(value)
                .or(default.pointer(path).and_then(|d| d.get(key)))
            {
                Some(value) => fields.insert((*key).into(), value.clone()),
                None => fields.remove(*key),
            };
        }
    };
    let patch = Value::Object(patch.clone());
    apply("", &patch, &SESSION);
    let audio = &patch["audio"];
    let input = ["format", "transcription", "turn_detection"];
    apply("/audio/input", &audio["input"], &input);
    apply("/audio/output", &audio["output"], &["format", "voice"]);
    for (path, lost) in [
        (
            "/audio/input/turn_detection",
            &["threshold", "eagerness"][..],
        ),
        (
            "/audio/input/transcription",
            &["model", "prompt", "delay", "keywords", "languages"][..],
        ),
    ] {
        if let Some(Value::Object(fields)) = object.pointer_mut(path) {
            fields.retain(|key, _| !lost.contains(&key.as_str()));
        }
    }
}

/// What the running session needs to know of its configuration.
#[derive(Clone)]
pub(super) struct Settings {
    pub input: Format,
    pub output: Format,
    /// The client marks the turns itself.
    pub manual: bool,
    /// The setup without its model.
    fields: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::read(&initial("")).expect("the initial session is valid")
    }
}

impl Settings {
    pub fn uplink(&self) -> Transcoder {
        // Gemini accepts any input rate, so there is nothing to resample.
        Transcoder::new(self.input, Format::pcm(self.input.rate)).expect("the rate is unchanged")
    }

    pub fn setup(&self, model: &str) -> Value {
        let mut setup = self.fields.clone();
        setup.insert("model".into(), format!("models/{model}").into());
        setup.into()
    }

    /// Both lead to the same setup, so the session can go on.
    pub fn compatible(&self, other: &Self) -> bool {
        self.fields == other.fields
    }

    pub fn read(object: &Value) -> Result<Self> {
        let session = RealtimeSessionCreateRequest::deserialize(object)
            .map_err(|cause| error("session", cause.to_string()))?;
        let audio = session.audio.flatten();
        let (input, output) =
            audio.map_or((None, None), |a| (a.input.flatten(), a.output.flatten()));

        let modalities = session.output_modalities.flatten().unwrap_or_default();
        let spoken = match modalities[..] {
            [Modality::Audio] => true,
            [Modality::Text] => false,
            _ => {
                return Err(error(
                    "session.output_modalities",
                    "must be one of text or audio",
                ));
            }
        };
        let mut generation =
            json!({ "responseModalities": [if spoken { "AUDIO" } else { "TEXT" }] });
        if let Some(MaxTokens::Number(max)) = session.max_output_tokens.flatten() {
            generation["maxOutputTokens"] = max.into();
        }
        let (output_format, voice) =
            output.map_or((None, None), |o| (o.format.flatten(), o.voice.flatten()));
        match voice {
            Some(Voice::Text(name)) if !openai_voice(&name) => {
                generation["speechConfig"] =
                    json!({ "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": name } } });
            }
            Some(Voice::RealtimeAudioConfigOutputVoiceID(_)) => {
                let reason = "custom voices belong to their provider";
                return Err(error("session.audio.output.voice", reason));
            }
            _ => {}
        }

        let mut fields = Map::new();
        fields.insert("generationConfig".into(), generation);
        if spoken {
            fields.insert("outputAudioTranscription".into(), json!({}));
        }
        if let Some(text) = session.instructions.flatten().filter(|t| !t.is_empty()) {
            let instruction = json!({ "parts": [{ "text": text }] });
            fields.insert("systemInstruction".into(), instruction);
        }
        let choice = session.tool_choice.flatten();
        if let Some(tools) = tools(session.tools.flatten(), choice)? {
            fields.insert("tools".into(), tools);
        }

        let (format, transcription, detection) = input.map_or((None, None, None), |i| {
            (
                i.format.flatten(),
                i.transcription.flatten(),
                i.turn_detection.flatten(),
            )
        });
        if let Some(transcription) = transcription {
            let mut config = json!({});
            if let Some(language) = transcription.language.flatten() {
                config["languageHints"] = json!({ "languageCodes": [language] });
            }
            fields.insert("inputAudioTranscription".into(), config);
        }
        let manual = matches!(detection, None | Some(TurnDetection::Variant3(())));
        fields.insert("realtimeInputConfig".into(), activity(detection)?);
        Ok(Self {
            input: format.map_or(PCM_24K, self::format),
            output: output_format.map_or(PCM_24K, self::format),
            manual,
            fields,
        })
    }
}

fn format(format: WireFormat) -> Format {
    let companded = |encoding| Format {
        encoding,
        rate: 8_000,
    };
    match format {
        WireFormat::RealtimeAudioFormatsAudioPCM(_) => PCM_24K,
        WireFormat::RealtimeAudioFormatsAudioPCMU(_) => companded(Encoding::Ulaw),
        WireFormat::RealtimeAudioFormatsAudioPCMA(_) => companded(Encoding::Alaw),
    }
}

fn activity(detection: Option<TurnDetection>) -> Result<Value> {
    let mut automatic = json!({ "disabled": false });
    let (create, interrupt) = match detection {
        // Input alone never stops a response, only response.cancel does.
        None | Some(TurnDetection::Variant3(())) => {
            return Ok(json!({
                "automaticActivityDetection": { "disabled": true },
                "activityHandling": "NO_INTERRUPTION",
            }));
        }
        Some(TurnDetection::RealtimeAudioInputTurnDetectionServerVad(vad)) => {
            if vad.idle_timeout_ms.flatten().is_some() {
                let field = "session.audio.input.turn_detection.idle_timeout_ms";
                return Err(error(field, "not available for the selected upstream"));
            }
            if let Some(padding) = vad.prefix_padding_ms.flatten() {
                automatic["prefixPaddingMs"] = padding.into();
            }
            if let Some(silence) = vad.silence_duration_ms.flatten() {
                automatic["silenceDurationMs"] = silence.into();
            }
            (vad.create_response, vad.interrupt_response)
        }
        Some(TurnDetection::RealtimeAudioInputTurnDetectionSemanticVad(vad)) => {
            (vad.create_response, vad.interrupt_response)
        }
    };
    if create.flatten() == Some(false) {
        let field = "session.audio.input.turn_detection.create_response";
        let reason = "the selected upstream always answers detected speech, \
             set turn_detection to null to create responses yourself";
        return Err(error(field, reason));
    }
    let handling = if interrupt.flatten() == Some(false) {
        "NO_INTERRUPTION"
    } else {
        "START_OF_ACTIVITY_INTERRUPTS"
    };
    Ok(json!({ "automaticActivityDetection": automatic, "activityHandling": handling }))
}

fn tools(
    tools: Option<RealtimeToolsConfig>,
    choice: Option<RealtimeToolChoiceConfig>,
) -> Result<Option<Value>> {
    match choice {
        None | Some(RealtimeToolChoiceConfig::ToolChoiceOptions(ToolChoiceOptions::Auto)) => {}
        Some(RealtimeToolChoiceConfig::ToolChoiceOptions(ToolChoiceOptions::None)) => {
            return Ok(None);
        }
        Some(_) => {
            let reason = "the selected upstream cannot force a tool call";
            return Err(error("session.tool_choice", reason));
        }
    }
    let mut functions = Vec::new();
    for tool in tools.into_iter().flatten() {
        let RealtimeToolsConfigUnion::RealtimeFunctionTool(tool) = tool else {
            return Err(error("session.tools", "only function tools are available"));
        };
        let Some(name) = tool.name.flatten() else {
            return Err(error("session.tools.name", "required"));
        };
        let description = tool.description.flatten().unwrap_or_default();
        let mut function = json!({ "name": name, "description": description });
        if let Some(schema) = tool.parameters.flatten() {
            function["parametersJsonSchema"] = schema;
        }
        functions.push(function);
    }
    Ok((!functions.is_empty()).then(|| json!([{ "functionDeclarations": functions }])))
}

/// An image can only be passed on if the client sent its bytes.
pub(super) fn image(url: &str) -> Result<Value> {
    let (mime, data) =
        data_url(url).ok_or_else(|| error("image_url", "only Base64 data URLs are supported"))?;
    Ok(json!({ "inlineData": { "mimeType": mime, "data": data } }))
}
