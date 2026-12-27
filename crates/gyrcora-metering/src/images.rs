use crate::{Meter, Metric::*, Observe, Part, generation::wire_name};
use gyrcora_protocol::openai::images::*;
use serde::{Deserialize, Deserializer, de::IgnoredAny};

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "type")]
    kind: Option<String>,
    model: Option<String>,
    size: Option<String>,
    quality: Option<String>,
    data: Option<Vec<IgnoredAny>>,
    usage: Option<Tokens>,
}

#[derive(Deserialize)]
struct Tokens {
    input_tokens: i64,
    output_tokens: i64,
    input_tokens_details: Option<Details>,
    output_tokens_details: Option<Details>,
}

#[derive(Deserialize)]
struct Details {
    image_tokens: Option<i64>,
}

impl Meter {
    pub(crate) fn image<'de, D: Deserializer<'de>>(
        &mut self,
        part: Part,
        de: D,
    ) -> Result<(), D::Error> {
        let r = Reply::deserialize(de)?;
        match part {
            Part::Event
                if matches!(
                    r.kind.as_deref(),
                    Some("image_generation.completed" | "image_edit.completed")
                ) =>
            {
                self.image_done()
            }
            Part::Event => return Ok(()),
            _ => self.set(Images, r.data.map(|v| v.len() as i64)),
        }
        self.model(r.model.as_deref());
        self.usage.actual_size = r.size;
        self.usage.actual_quality = r.quality;
        if let Some(t) = r.usage {
            self.image_tokens(
                t.input_tokens,
                t.output_tokens,
                t.input_tokens_details.and_then(|d| d.image_tokens),
                t.output_tokens_details.and_then(|d| d.image_tokens),
            );
        }
        Ok(())
    }

    fn image_tokens(
        &mut self,
        input: i64,
        output: i64,
        image_input: Option<i64>,
        image_output: Option<i64>,
    ) {
        self.set(InputTokens, Some(input));
        self.set(OutputTokens, Some(output));
        self.set(ImageInputTokens, image_input);
        self.set(ImageOutputTokens, Some(image_output.unwrap_or(output)));
    }

    fn image_done(&mut self) {
        *self.usage.quantities.entry(Images).or_default() += 1;
    }
}

impl Observe for ImageUsage {
    fn observe(&self, m: &mut Meter) {
        m.image_tokens(
            self.input_tokens,
            self.output_tokens,
            Some(self.input_tokens_details.image_tokens),
            self.output_tokens_details.as_ref().map(|d| d.image_tokens),
        );
    }
}

impl Observe for ImagesResponse {
    fn observe(&self, m: &mut Meter) {
        m.model(self.model.as_deref());
        m.usage.actual_size = wire_name(&self.size);
        m.usage.actual_quality = wire_name(&self.quality);
        m.set(Images, self.data.as_ref().map(|v| v.len() as i64));
        if let Some(u) = &self.usage {
            u.observe(m);
        }
    }
}

impl Observe for ImageCompletedEvent {
    fn observe(&self, m: &mut Meter) {
        m.image_done();
        m.usage.actual_size = Some(self.size.clone());
        m.usage.actual_quality = wire_name(&self.quality);
        self.usage.observe(m);
    }
}

impl Observe for ImageGenerationStreamEvent {
    fn observe(&self, m: &mut Meter) {
        if let Self::Completed(event) = self {
            event.observe(m);
        }
    }
}
impl Observe for ImageEditStreamEvent {
    fn observe(&self, m: &mut Meter) {
        if let Self::Completed(event) = self {
            event.observe(m);
        }
    }
}
