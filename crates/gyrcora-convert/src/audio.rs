//! OpenAI speech and recognition on a Gemini model that accepts audio.
//! Keep compressed bytes in the format the caller requested. A URI, a
//! different codec or missing timestamps must not masquerade as that format.
use crate::{
    ConversionError, GEMINI, Reply, codec,
    family::{self, error},
    generation::base64,
    media::{form, gemini_model},
    state::Turn,
};
use bytes::Bytes;
use futures_util::TryStreamExt;
use gyrcora_protocol::{
    Operation, OperationKind as Kind,
    openai::audio::{
        AudioResponseFormat as Format, CreateSpeechRequestBody, SpeechStreamFormat, SpeechVoice,
    },
    transport::{Body, Request, Response, StreamError},
};
use http::{HeaderValue, header};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, ConversionError>;

pub(crate) fn select(source: Operation, supported: &[Operation]) -> Option<Operation> {
    match source.kind() {
        Kind::CreateSpeech | Kind::CreateTranscription | Kind::CreateTranslation
            if supported.contains(&GEMINI) =>
        {
            Some(GEMINI)
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Output {
    Speech(Format),
    Transcript { plain: bool, translate: bool },
}

impl Output {
    fn mime(self) -> &'static str {
        match self {
            Self::Speech(Format::Mp3) => "audio/mpeg",
            Self::Speech(Format::Wav) => "audio/wav",
            Self::Speech(Format::Opus) => "audio/ogg",
            Self::Speech(Format::Pcm) => "audio/pcm",
            Self::Speech(_) => "application/octet-stream",
            Self::Transcript { plain: true, .. } => "text/plain; charset=utf-8",
            Self::Transcript { .. } => "application/json",
        }
    }
}

pub(crate) async fn prepare(
    source: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let (body, output, sse) = if source.kind() == Kind::CreateSpeech {
        speech(family::parse(&request.body)?, &turn)?
    } else {
        recognize(request, source.kind() == Kind::CreateTranslation, &turn).await?
    };
    let model = turn.model.as_deref().or(turn.client_model.as_deref());
    let method = if sse {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    let mut target = family::json_request(gemini_model(model, method)?, &body)?;
    if sse {
        target.query = Some("alt=sse".into());
        target.headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/event-stream"),
        );
    }
    let reply = Reply::new(source, move |response| async move {
        convert(response, output, sse, turn).await
    });
    Ok((target, reply))
}

fn speech(input: CreateSpeechRequestBody, turn: &Turn) -> Result<(Value, Output, bool)> {
    let format = input.response_format.unwrap_or(Format::Mp3);
    let mime = match format {
        Format::Mp3 => "AUDIO_MP3",
        Format::Wav => "AUDIO_WAV",
        Format::Opus => "AUDIO_OGG_OPUS",
        Format::Pcm => "AUDIO_L16",
        Format::Aac | Format::Flac => {
            return Err(error(
                "response_format",
                "the target cannot return this audio codec",
            ));
        }
    };
    let voice = match input.voice {
        SpeechVoice::Name(voice) => {
            let name = if family::openai_voice(&voice) {
                turn.applied
                    .loss("voice", "OpenAI preset unavailable, using Gemini Kore");
                "Kore"
            } else {
                &voice
            };
            json!({"prebuiltVoiceConfig":{"voiceName":name}})
        }
        SpeechVoice::Custom(voice) => json!({"voice":voice.id}),
    };
    let mut audio = json!({"mimeType":mime,"delivery":"INLINE"});
    if format == Format::Pcm {
        audio["sampleRate"] = 24000.into();
    }
    let mut body = json!({
        "contents":[{"role":"user","parts":[{"text":input.input}]}],
        "generationConfig":{"responseModalities":["AUDIO"],"speechConfig":{"voiceConfig":voice},"responseFormat":{"audio":audio}}
    });
    if let Some(instructions) = input.instructions {
        body["systemInstruction"] = json!({"parts":[{"text":instructions}]})
    }
    if input.speed.is_some() {
        turn.applied
            .loss("speed", "target has no numeric speed control")
    }
    for key in input.rest.keys() {
        turn.applied.unknown(key)
    }
    Ok((
        body,
        Output::Speech(format),
        input.stream_format == Some(SpeechStreamFormat::Sse),
    ))
}

async fn recognize(
    request: Request,
    translate: bool,
    turn: &Turn,
) -> Result<(Value, Output, bool)> {
    let mut file = None;
    let mut plain = false;
    let mut streaming = false;
    let mut language = Vec::new();
    let mut keywords = Vec::new();
    let mut prompt = None;
    let mut config = json!({});
    for part in form::read(&request).await? {
        let field = part
            .name
            .as_deref()
            .ok_or_else(|| error("form", "missing field name"))?;
        match field {
            "file" => {
                if file.is_some() {
                    return Err(error("file", "expected one recording"));
                }
                let mime = part
                    .mime
                    .as_deref()
                    .and_then(|m| m.split(';').next())
                    .filter(|m| m.starts_with("audio/"))
                    .or_else(|| match part.filename.as_deref()?.rsplit('.').next()? {
                        "wav" => Some("audio/wav"),
                        "mp3" => Some("audio/mpeg"),
                        "flac" => Some("audio/flac"),
                        "m4a" | "mp4" => Some("audio/mp4"),
                        "webm" => Some("audio/webm"),
                        "ogg" => Some("audio/ogg"),
                        _ => None,
                    })
                    .ok_or_else(|| error("file", "unknown audio media type"))?;
                file =
                    Some(json!({"inlineData":{"mimeType":mime,"data":base64::encode(&part.data)}}));
            }
            "model" => {}
            "language" | "languages[]" | "languages" => language.push(part.text()?.to_owned()),
            "keywords[]" | "keywords" => keywords.push(part.text()?.to_owned()),
            "prompt" => prompt = Some(part.text()?.to_owned()),
            "temperature" => {
                config["temperature"] = part
                    .text()?
                    .parse::<serde_json::Number>()
                    .map_err(|_| error(field, "invalid temperature"))?
                    .into()
            }
            "response_format" => {
                plain = match part.text()? {
                    "text" => true,
                    "json" => false,
                    _ => {
                        return Err(error(
                            field,
                            "the target cannot guarantee timestamps, segments or speaker labels",
                        ));
                    }
                }
            }
            "stream" if !translate => {
                streaming = part
                    .text()?
                    .parse::<bool>()
                    .map_err(|_| error(field, "invalid stream flag"))?
            }
            "timestamp_granularities[]"
            | "timestamp_granularities"
            | "known_speaker_references[]" => {
                return Err(error(
                    field,
                    "target does not supply the requested alignment",
                ));
            }
            other => turn.applied.unknown(other),
        }
    }
    let file = file.ok_or_else(|| error("file", "missing recording"))?;
    let mut parts = vec![file];
    if translate {
        // Gemini translationConfig is Live-only. Speech-to-text translation
        // on GenerateContent is a model instruction.
        parts.push(json!({"text":"Translate the recording into English. Return only the translated transcript."}));
        turn.applied
            .loss("translation", "translated by the target generation model");
    } else {
        let mut transcription = json!({"mode":"VERBATIM"});
        if !language.is_empty() {
            transcription["languageCodes"] = language.into()
        }
        if !keywords.is_empty() {
            transcription["customVocabulary"] = keywords.into()
        }
        config["audioTranscriptionConfig"] = transcription;
    }
    let mut body = json!({"contents":[{"role":"user","parts":parts}],"generationConfig":config});
    if let Some(prompt) = prompt {
        body["systemInstruction"] = json!({"parts":[{"text":prompt}]})
    }
    Ok((body, Output::Transcript { plain, translate }, streaming))
}

#[derive(Default)]
struct Recording {
    audio: Vec<u8>,
    text: String,
    usage: Option<Value>,
    finished: bool,
    received: bool,
}

impl Recording {
    fn push(&mut self, value: &Value, output: Output, limit: usize, sse: bool) -> Result<Vec<u8>> {
        if value.get("error").is_some_and(|e| !e.is_null()) {
            return Err(error("audio", "upstream audio generation failed"));
        }
        let mut out = Vec::new();
        if let Some(u) = value.get("usageMetadata")
            && let (Some(i), Some(o)) = (
                u["promptTokenCount"].as_u64(),
                u["candidatesTokenCount"].as_u64(),
            )
        {
            let o = o
                .checked_add(u["thoughtsTokenCount"].as_u64().unwrap_or(0))
                .ok_or_else(|| error("usage", "token count overflow"))?;
            let total = i
                .checked_add(o)
                .ok_or_else(|| error("usage", "token count overflow"))?;
            self.usage = Some(json!({"input_tokens":i,"output_tokens":o,"total_tokens":total}));
        }
        let candidate = &value["candidates"][0];
        if let Some(reason) = candidate["finishReason"].as_str() {
            if reason != "STOP" {
                return Err(error("finishReason", "incomplete audio generation"));
            }
            self.finished = true;
        }
        for part in candidate["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if part["thought"] == true {
                continue;
            }
            let event = match output {
                Output::Speech(format) => {
                    let Some(data) = part.get("inlineData") else {
                        continue;
                    };
                    let mime = data["mimeType"]
                        .as_str()
                        .unwrap_or_default()
                        .split(';')
                        .next()
                        .unwrap_or_default();
                    let valid = mime == output.mime()
                        || matches!(
                            (format, mime),
                            (Format::Pcm, "audio/L16" | "audio/l16")
                                | (Format::Wav, "audio/x-wav")
                                | (Format::Mp3, "audio/mp3")
                                | (Format::Opus, "audio/opus")
                        );
                    if !valid {
                        return Err(error("audio.mimeType", "target returned a different codec"));
                    }
                    let encoded = data["data"]
                        .as_str()
                        .ok_or_else(|| error("audio", "missing inline bytes"))?;
                    let bytes =
                        base64::decode(encoded).ok_or_else(|| error("audio", "invalid base64"))?;
                    if bytes.is_empty() {
                        continue;
                    }
                    self.received = true;
                    if !sse {
                        if self.audio.len() + bytes.len() > limit {
                            return Err(error("audio", "audio exceeds response limit"));
                        }
                        self.audio.extend(bytes);
                        continue;
                    }
                    json!({"type":"speech.audio.delta","audio":encoded})
                }
                Output::Transcript { .. } => {
                    let Some(text) = part["audioTranscription"]["text"]
                        .as_str()
                        .or_else(|| part["text"].as_str())
                    else {
                        continue;
                    };
                    if self.text.len() + text.len() > limit {
                        return Err(error("text", "transcript exceeds response limit"));
                    }
                    self.received = true;
                    self.text.push_str(text);
                    if !sse {
                        continue;
                    }
                    json!({"type":"transcript.text.delta","delta":text})
                }
            };
            out.extend_from_slice(format!("data: {event}\n\n").as_bytes());
        }
        Ok(out)
    }

    fn finish(self, output: Output, sse: bool) -> Result<Bytes> {
        if !self.received || !self.finished {
            return Err(error("audio", "missing content or terminal event"));
        }
        let body = match output {
            Output::Speech(_) if !sse => return Ok(self.audio.into()),
            Output::Speech(_) => {
                json!({"type":"speech.audio.done","usage":self.usage.ok_or_else(||error("usage","missing speech usage"))?})
            }
            Output::Transcript { plain: true, .. } if !sse => return Ok(self.text.into()),
            Output::Transcript { translate, .. } => {
                let mut body = json!({"text":self.text});
                if !translate && let Some(mut counts) = self.usage {
                    counts["type"] = "tokens".into();
                    body["usage"] = counts
                }
                if sse {
                    body["type"] = "transcript.text.done".into()
                }
                body
            }
        };
        Ok(if sse {
            format!("data: {body}\n\n").into()
        } else {
            body.to_string().into()
        })
    }
}

fn processing(e: ConversionError) -> StreamError {
    StreamError::Processing(Box::new(e))
}

async fn convert(
    mut response: Response,
    output: Output,
    sse: bool,
    turn: Turn,
) -> Result<Response> {
    let upstream_stream = response
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    let mut state = Recording::default();
    if upstream_stream && sse {
        let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
        let mut events = codec::events(body, turn.event_limit);
        response.body = Body::Stream(Box::pin(async_stream::try_stream! {
            while let Some(event)=events.try_next().await?{
                if event.data=="[DONE]"{continue}
                let value:Value=serde_json::from_slice(&event.data).map_err(|_|processing(error("audio","invalid stream event")))?;
                let bytes=state.push(&value,output,turn.limit,true).map_err(processing)?;
                if !bytes.is_empty(){yield Bytes::from(bytes);}
            }
            yield state.finish(output,true).map_err(processing)?;
        }));
    } else {
        response = family::collect(response, turn.limit).await?;
        let value: Value = family::parse(&response.body)?;
        let mut bytes = state.push(&value, output, turn.limit, sse)?;
        bytes.extend_from_slice(&state.finish(output, sse)?);
        response.body = Body::Complete(bytes.into());
    }
    response.headers.clear();
    response.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(if sse {
            "text/event-stream"
        } else {
            output.mime()
        }),
    );
    Ok(response)
}
