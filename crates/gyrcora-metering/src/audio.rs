use crate::{Meter, Metric::*, Observe, Part};
use gyrcora_protocol::openai::audio::*;
use serde::{Deserialize, Deserializer};
use serde_json::Number;

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "type")]
    kind: Option<String>,
    duration: Option<Number>,
    usage: Option<Usage>,
}
#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    #[serde(alias = "input_tokens_details")]
    input_token_details: Option<TranscriptionInputTokenDetails>,
    seconds: Option<Number>,
}

impl Meter {
    /// A successful binary speech response has no JSON usage envelope.
    pub fn speech_returned(&mut self) {
        self.speech_done = true;
    }

    pub(crate) fn audio<'de, D: Deserializer<'de>>(
        &mut self,
        part: Part,
        de: D,
    ) -> Result<(), D::Error> {
        let r = Reply::deserialize(de)?;
        if matches!(part, Part::Event)
            && !matches!(
                r.kind.as_deref(),
                Some("speech.audio.done" | "transcript.text.done")
            )
        {
            return Ok(());
        }
        if r.kind.as_deref() == Some("speech.audio.done") {
            self.speech_returned();
        }
        if let Some(u) = r.usage {
            self.set(InputTokens, u.input_tokens);
            self.set(OutputTokens, u.output_tokens);
            self.set(
                AudioInputTokens,
                u.input_token_details.and_then(|d| d.audio_tokens),
            );
            if let Some(seconds) = u.seconds {
                self.audio_duration(&seconds);
                return Ok(());
            }
        }
        if let Some(seconds) = &r.duration {
            self.audio_duration(seconds);
        }
        Ok(())
    }

    pub(crate) fn audio_duration(&mut self, seconds: &Number) {
        self.duration(AudioMilliseconds, seconds);
    }

    pub(crate) fn duration(&mut self, metric: crate::Metric, seconds: &Number) {
        if let Some(ms) = seconds.as_f64().map(|s| (s * 1000.0).round())
            && (0.0..u64::MAX as f64).contains(&ms)
        {
            self.usage.quantities.insert(metric, ms as u64);
        } else {
            self.incomplete();
        }
    }
}

impl Observe for SpeechAudioEvent {
    fn observe(&self, m: &mut Meter) {
        if let Self::Done(e) = self {
            m.speech_returned();
            m.set(InputTokens, Some(e.usage.input_tokens));
            m.set(OutputTokens, Some(e.usage.output_tokens));
        }
    }
}
impl Observe for TranscriptionTokenUsage {
    fn observe(&self, m: &mut Meter) {
        m.set(InputTokens, Some(self.input_tokens));
        m.set(OutputTokens, Some(self.output_tokens));
        m.set(
            AudioInputTokens,
            self.input_token_details
                .as_ref()
                .and_then(|d| d.audio_tokens),
        );
    }
}
impl Observe for TranscriptionUsage {
    fn observe(&self, m: &mut Meter) {
        match self {
            Self::Tokens(u) => u.observe(m),
            Self::Duration(u) => m.audio_duration(&u.seconds),
            // The converter enables exhaustive wire enums in combined builds.
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
}
impl Observe for TranscriptionJson {
    fn observe(&self, m: &mut Meter) {
        if let Some(u) = &self.usage {
            u.observe(m);
        }
    }
}
impl Observe for TranscriptionDiarized {
    fn observe(&self, m: &mut Meter) {
        m.audio_duration(&self.duration);
        if let Some(u) = &self.usage {
            u.observe(m);
        }
    }
}
impl Observe for TranscriptionVerbose {
    fn observe(&self, m: &mut Meter) {
        m.audio_duration(
            self.usage
                .as_ref()
                .map(|u| &u.seconds)
                .unwrap_or(&self.duration),
        );
    }
}
impl Observe for TranslationVerbose {
    fn observe(&self, m: &mut Meter) {
        m.audio_duration(&self.duration);
    }
}
impl Observe for TranscriptionStreamEvent {
    fn observe(&self, m: &mut Meter) {
        if let Self::Text(TranscriptionTextStreamEvent::Done(e)) = self
            && let Some(u) = &e.usage
        {
            u.observe(m);
        }
    }
}
