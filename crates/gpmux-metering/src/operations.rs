//! Only read usage-bearing metadata. Step totals are snapshots of the whole
//! interaction, never deltas to add together. A retrieval is not a new run.
use crate::{Meter, Metric::*, Observe, Part};
use gpmux_protocol::gemini::interactions::InteractionUsage;
use serde::{Deserialize, Deserializer};

#[derive(Deserialize, Default)]
struct Summary {
    model: Option<String>,
    service_tier: Option<String>,
    status: Option<String>,
    usage: Option<InteractionUsage>,
}

#[derive(Deserialize)]
struct Total {
    total_usage: Option<InteractionUsage>,
}

#[derive(Deserialize)]
struct Event {
    event_type: String,
    interaction: Option<Summary>,
    status: Option<String>,
    usage: Option<InteractionUsage>,
    total_usage: Option<InteractionUsage>,
    delta: Option<Total>,
}

fn terminal(status: Option<&str>) -> bool {
    matches!(
        status,
        Some(
            "completed"
                | "requires_action"
                | "incomplete"
                | "failed"
                | "cancelled"
                | "requires_continuation"
        )
    )
}

impl Meter {
    pub(crate) fn interaction<'de, D: Deserializer<'de>>(
        &mut self,
        part: Part,
        de: D,
        decision: bool,
    ) -> Result<(), D::Error> {
        let mut summary = match part {
            Part::Event => {
                let event = Event::deserialize(de)?;
                let mut summary = event.interaction.unwrap_or_default();
                summary.status = event.status.or(summary.status);
                if event.event_type == "interaction.completed" {
                    summary.status = Some("completed".into());
                }
                summary.usage = summary
                    .usage
                    .or(event.total_usage)
                    .or(event.usage)
                    .or_else(|| event.delta.and_then(|d| d.total_usage));
                summary
            }
            _ => Summary::deserialize(de)?,
        };
        self.model(summary.model.as_deref());
        if summary.service_tier.is_some() {
            self.usage.actual_service_tier = summary.service_tier.take();
        }
        if let Some(usage) = summary.usage {
            usage.observe(self);
            self.awaiting_stop = !decision;
        }
        if terminal(summary.status.as_deref()) {
            self.awaiting_stop = false;
        }
        Ok(())
    }

    pub(crate) fn rerank<'de, D: Deserializer<'de>>(&mut self, de: D) -> Result<(), D::Error> {
        #[derive(Deserialize, Default)]
        struct Counts {
            input_tokens: Option<i64>,
            output_tokens: Option<i64>,
            search_units: Option<i64>,
            prompt_tokens: Option<i64>,
            total_tokens: Option<i64>,
        }
        #[derive(Deserialize, Default)]
        struct Meta {
            billed_units: Option<Counts>,
            tokens: Option<Counts>,
        }
        #[derive(Deserialize)]
        struct Response {
            model: Option<String>,
            usage: Option<Counts>,
            tokens: Option<Counts>,
            meta: Option<Meta>,
        }
        let r = Response::deserialize(de)?;
        self.model(r.model.as_deref());
        let usage = r.usage.unwrap_or_default();
        let meta = r.meta.unwrap_or_default();
        let billed = meta.billed_units.unwrap_or_default();
        let tokens = r.tokens.unwrap_or_default();
        let raw = meta.tokens.unwrap_or_default();
        self.set(
            InputTokens,
            usage
                .prompt_tokens
                .or(usage.input_tokens)
                .or(usage.total_tokens)
                .or(tokens.input_tokens)
                .or(billed.input_tokens)
                .or(raw.input_tokens),
        );
        self.set(
            OutputTokens,
            usage
                .output_tokens
                .or(tokens.output_tokens)
                .or(billed.output_tokens)
                .or(raw.output_tokens),
        );
        if let Some(units) = usage.search_units.or(billed.search_units) {
            self.set(Custom("search_units".into()), Some(units));
        }
        Ok(())
    }
}

impl Observe for InteractionUsage {
    fn observe(&self, m: &mut Meter) {
        let Ok(input) = self.total_input_tokens.map(i64::try_from).transpose() else {
            return m.incomplete();
        };
        let Ok(cached) = self.total_cached_tokens.map(i64::try_from).transpose() else {
            return m.incomplete();
        };
        let output = match (self.total_output_tokens, self.total_thought_tokens) {
            (None, None) => None,
            (o, t) => {
                let Some(n) = o
                    .unwrap_or(0)
                    .checked_add(t.unwrap_or(0))
                    .and_then(|n| i64::try_from(n).ok())
                else {
                    return m.incomplete();
                };
                Some(n)
            }
        };
        if input.is_none() && output.is_none() {
            return;
        }
        m.snapshot(input, cached, None, output);
        if let Some(n) = self.total_thought_tokens {
            m.usage.quantities.insert(ReasoningTokens, n);
        }
        if let Some(n) = self.total_tool_use_tokens {
            m.usage.quantities.insert(ToolInputTokens, n);
        }
        for (entries, audio, image, video) in [
            (
                &self.input_tokens_by_modality,
                AudioInputTokens,
                ImageInputTokens,
                VideoInputTokens,
            ),
            (
                &self.output_tokens_by_modality,
                AudioOutputTokens,
                ImageOutputTokens,
                VideoOutputTokens,
            ),
        ] {
            for entry in entries {
                let metric = match entry.modality.as_str() {
                    "audio" | "AUDIO" => audio.clone(),
                    "image" | "IMAGE" => image.clone(),
                    "video" | "VIDEO" => video.clone(),
                    _ => continue,
                };
                m.usage.quantities.insert(metric, entry.tokens);
            }
        }
    }
}
