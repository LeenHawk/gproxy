//! Responses `input_audio` parts and the new hosted items that other dialects
//! cannot carry (persistent-reasoning timing items, video understanding).
use crate::{
    transform::{Report, TransformError, TransformErrorKind},
    wire::openai::responses::{input as i, media as m, response as o},
};

/// Inline audio taken from a Responses `input_audio` part.
pub(crate) struct InlineAudio {
    /// Lower-case media type: the declared `format.type`, else the data URL's.
    pub mime: String,
    /// Standard base64 payload without the data URL prefix.
    pub data: String,
    pub sample_rate: Option<i64>,
}

/// Only an inline base64 data URL can cross dialects; an uploaded `file_id`
/// has no data here.
pub(crate) fn inline(part: &m::ResponseInputAudio) -> Result<InlineAudio, TransformError> {
    if part.file_id.is_some() {
        return Err(TransformError::missing_metadata(
            "input_audio.file_id resource data",
        ));
    }
    let url = part
        .audio_url
        .as_deref()
        .ok_or_else(|| TransformError::missing_metadata("input_audio.audio_url"))?;
    let invalid = || TransformError::shape("input_audio.audio_url", "expected a base64 data URL");
    let (header, data) = url
        .trim_start()
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(','))
        .ok_or_else(invalid)?;
    let mut parameters = header.split(';');
    let url_mime = parameters.next().unwrap_or_default().trim();
    if !parameters.any(|v| v.trim().eq_ignore_ascii_case("base64")) {
        return Err(invalid());
    }
    let mime = match &part.format {
        Some(format) => format.type_.as_str(),
        None => url_mime,
    }
    .to_ascii_lowercase();
    if mime.is_empty() {
        return Err(TransformError::missing_metadata("input_audio.format.type"));
    }
    Ok(InlineAudio {
        mime,
        data: data.trim().to_owned(),
        sample_rate: part.format.as_ref().and_then(|v| v.sample_rate),
    })
}

/// A Responses `input_audio` part holding inline audio of the given media type.
pub(crate) fn part(mime: &str, data: &str) -> m::ResponseInputAudio {
    let mut audio = m::ResponseInputAudio::builder(m::ResponseInputAudioType::InputAudio).build();
    audio.audio_url = Some(format!("data:{mime};base64,{data}"));
    audio.format = Some(m::InputAudioFormat::builder(mime.to_owned()).build());
    audio
}

/// Timing items of persistent reasoning carry no content another dialect can
/// hold. Returns true when the history item is dropped.
pub(crate) fn omit_timing_input(item: &i::InputItem, report: &mut Report) -> bool {
    let timing = matches!(
        item,
        i::InputItem::ReasoningDeadline(_)
            | i::InputItem::CurrentTimeReminder(_)
            | i::InputItem::ClockCall(_)
            | i::InputItem::ClockCallOutput(_)
    );
    if timing {
        report.omitted(
            "input.persistent_reasoning",
            "target has no persistent reasoning deadline or hosted clock items",
        );
    }
    timing
}

/// Output items that are neither model text nor a client tool call: the
/// persistent-reasoning timing items and hosted video reads.
pub(crate) fn hosted_output(item: &o::ResponseOutputItem) -> bool {
    matches!(
        item,
        o::ResponseOutputItem::ReasoningDeadline(_)
            | o::ResponseOutputItem::CurrentTimeReminder(_)
            | o::ResponseOutputItem::ClockCall(_)
            | o::ResponseOutputItem::ClockCallOutput(_)
            | o::ResponseOutputItem::VideoMetadataCall(_)
            | o::ResponseOutputItem::VideoMetadataCallOutput(_)
            | o::ResponseOutputItem::VideoReadCall(_)
            | o::ResponseOutputItem::VideoReadCallOutput(_)
    )
}

/// `reasoning.experimental` (persistent reasoning) has no counterpart outside
/// Responses. No effort is substituted for it.
pub(crate) fn omit_experimental(config: &i::ReasoningConfig, report: &mut Report) {
    if config.experimental.is_some() {
        report.omitted(
            "reasoning.experimental",
            "target has no persistent reasoning",
        );
    }
}

/// Inline audio Gemini can take: a container format, not raw PCM.
pub(crate) fn gemini_audio(part: &m::ResponseInputAudio) -> Result<InlineAudio, TransformError> {
    let audio = inline(part)?;
    if audio.mime == "audio/pcm" || audio.sample_rate.is_some() {
        return Err(TransformError::unsupported(
            "input_audio.format",
            "Gemini inline audio needs a container format, not raw PCM",
        ));
    }
    Ok(audio)
}

/// Claude takes no audio input.
pub(crate) fn claude_audio(_: &m::ResponseInputAudio) -> Result<(), TransformError> {
    Err(TransformError::unsupported(
        "input_audio",
        "Claude has no audio input",
    ))
}

fn user_message(item: &i::InputItem) -> bool {
    match item {
        i::InputItem::Message(v) => v.role == i::InputMessageRole::User,
        i::InputItem::Easy(v) => v.role == i::MessageRole::User,
        _ => false,
    }
}

/// Message media a target cannot carry, settled before the content mapping
/// boundary, which would leave a failed part out without a report.
///
/// Video references and WebSocket buffer references exist only on Responses
/// and are refused wherever they appear. Audio that `audio` cannot map is
/// refused in the current user turn (the user messages that end the input)
/// and left out of earlier history with a report.
pub(crate) fn project_media<T>(
    items: &mut [i::InputItem],
    audio: fn(&m::ResponseInputAudio) -> Result<T, TransformError>,
    report: &mut Report,
) -> Result<(), TransformError> {
    let current = items
        .iter()
        .rposition(|item| !user_message(item))
        .map_or(0, |index| index + 1);
    for (index, item) in items.iter_mut().enumerate() {
        let parts = match item {
            i::InputItem::Message(v) => &mut v.content,
            i::InputItem::Easy(v) => match &mut v.content {
                i::MessageContent::Parts(parts) => parts,
                i::MessageContent::Text(_) => continue,
            },
            _ => continue,
        };
        let mut failure = None;
        parts.retain(|part| match part {
            i::InputContent::VideoReference(_) => {
                failure.get_or_insert(TransformError::unsupported(
                    "input_video_reference",
                    "video understanding runs only on Responses",
                ));
                true
            }
            i::InputContent::BufferReference(_) => {
                failure.get_or_insert(TransformError::unsupported(
                    "content_part_buffer_reference",
                    "content part buffers exist only on a Responses WebSocket",
                ));
                true
            }
            i::InputContent::Audio(part) => match audio(part) {
                Ok(_) => true,
                Err(error)
                    if index < current
                        && matches!(
                            error.kind(),
                            TransformErrorKind::Unsupported | TransformErrorKind::MissingMetadata
                        ) =>
                {
                    report.omitted(
                        "input_audio",
                        format!(
                            "left out of earlier history ({}: {})",
                            error.context(),
                            error.detail()
                        ),
                    );
                    false
                }
                Err(error) => {
                    failure.get_or_insert(error);
                    true
                }
            },
            _ => true,
        });
        if let Some(error) = failure {
            return Err(error);
        }
    }
    Ok(())
}
