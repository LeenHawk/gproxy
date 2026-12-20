//! Responses `input_audio` parts and the new hosted items that other dialects
//! cannot carry (persistent-reasoning timing items, video understanding).
use crate::{
    transform::{Report, TransformError},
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

/// Message media a target cannot carry at all. Video references and WebSocket
/// buffer references exist only on Responses; `audio` tells whether the target
/// takes inline audio. Checked up front because a part that fails at a content
/// mapping boundary would otherwise be left out silently.
pub(crate) fn refuse_media(items: &[i::InputItem], audio: bool) -> Result<(), TransformError> {
    for item in items {
        let parts = match item {
            i::InputItem::Message(v) => v.content.as_slice(),
            i::InputItem::Easy(v) => match &v.content {
                i::MessageContent::Parts(parts) => parts.as_slice(),
                i::MessageContent::Text(_) => continue,
            },
            _ => continue,
        };
        for part in parts {
            match part {
                i::InputContent::VideoReference(_) => {
                    return Err(TransformError::unsupported(
                        "input_video_reference",
                        "video understanding runs only on Responses",
                    ));
                }
                i::InputContent::BufferReference(_) => {
                    return Err(TransformError::unsupported(
                        "content_part_buffer_reference",
                        "content part buffers exist only on a Responses WebSocket",
                    ));
                }
                i::InputContent::Audio(_) if !audio => {
                    return Err(TransformError::unsupported(
                        "input_audio",
                        "target has no audio input",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
