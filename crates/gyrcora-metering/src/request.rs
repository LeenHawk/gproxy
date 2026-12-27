//! Per-operation projections prevent arbitrary extension fields (for example
//! "input_characters") from being mistaken for measurements.
use crate::{Meter, Observe, RequestFacts, generation::wire_name};
use gyrcora_protocol::{Dialect, Operation, OperationKind::*, gemini, openai};
use serde::{Deserialize, Deserializer};
use std::borrow::Cow;

impl RequestFacts {
    pub fn from_bytes(operation: Operation, bytes: &[u8]) -> serde_json::Result<Self> {
        let mut de = serde_json::Deserializer::from_slice(bytes);
        let facts = Self::read(operation, &mut de)?;
        de.end()?;
        Ok(facts)
    }

    pub(crate) fn read<'de, D: Deserializer<'de>>(
        operation: Operation,
        de: D,
    ) -> Result<Self, D::Error> {
        let mut facts = Self::default();
        match operation.kind() {
            CreateSpeech => {
                #[derive(Deserialize)]
                struct Speech<'a> {
                    model: String,
                    #[serde(borrow)]
                    input: Cow<'a, str>,
                }
                let r = Speech::deserialize(de)?;
                facts.model = Some(r.model);
                facts.input_characters = Some(r.input.chars().count() as u64);
            }
            CreateImage | EditImage => {
                #[derive(Deserialize)]
                struct Image {
                    model: Option<String>,
                    size: Option<String>,
                    quality: Option<String>,
                    n: Option<u64>,
                }
                let r = Image::deserialize(de)?;
                facts.model = r.model;
                facts.size = r.size;
                facts.quality = r.quality;
                facts.count = r.n;
            }
            CreateVideo if operation.dialect() == Dialect::Gemini => {
                #[derive(Deserialize)]
                struct Video {
                    parameters: Option<gemini::video::VideoGenerationParameters>,
                }
                facts.video_parameters(Video::deserialize(de)?.parameters.as_ref());
            }
            CreateVideo => {
                #[derive(Deserialize)]
                struct Video {
                    model: Option<String>,
                    seconds: Option<String>,
                    size: Option<String>,
                }
                let v = Video::deserialize(de)?;
                facts.model = v.model;
                facts.seconds = v.seconds.and_then(|s| s.parse().ok());
                facts.size = v.size;
            }
            CreateEmbedding => {
                #[derive(Deserialize)]
                struct Embedding {
                    model: Option<String>,
                    #[serde(alias = "outputDimensionality", alias = "output_dimensionality")]
                    dimensions: Option<u64>,
                }
                let r = Embedding::deserialize(de)?;
                facts.model = r.model;
                facts.dimensions = r.dimensions;
            }
            BatchEmbedContents => {
                #[derive(Deserialize)]
                struct Batch {
                    requests: Vec<serde::de::IgnoredAny>,
                }
                facts.count = Some(Batch::deserialize(de)?.requests.len() as u64);
            }
            _ => {
                #[derive(Deserialize)]
                struct Request {
                    model: Option<String>,
                    #[serde(alias = "serviceTier")]
                    service_tier: Option<String>,
                }
                let r = Request::deserialize(de)?;
                facts.model = r.model;
                facts.service_tier = r.service_tier;
            }
        }
        Ok(facts)
    }

    fn video_parameters(&mut self, params: Option<&gemini::video::VideoGenerationParameters>) {
        if let Some(p) = params {
            self.size = p.resolution.clone();
            self.seconds = p.duration_seconds.and_then(|n| n.try_into().ok());
            self.count = p.sample_count.and_then(|n| n.try_into().ok());
        }
    }
}

impl Observe for openai::audio::CreateSpeechRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.model = Some(self.model.clone());
        m.usage.request.input_characters = Some(self.input.chars().count() as u64);
    }
}

impl Observe for openai::audio::CreateTranscriptionMultipartForm {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.model = Some(self.model.clone());
    }
}

impl Observe for openai::audio::CreateTranslationMultipartForm {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.model = Some(self.model.clone());
    }
}

macro_rules! image_request {
    ($($body:ty),*) => {$(
        impl Observe for $body {
            fn observe(&self, m: &mut Meter) {
                let r = &mut m.usage.request;
                r.model = self.model.clone().flatten();
                r.count = self.n.flatten().and_then(|n| n.try_into().ok());
                r.size = wire_name(&self.size);
                r.quality = wire_name(&self.quality);
            }
        }
    )*}
}

image_request!(
    openai::images::CreateImageRequestBody,
    openai::images::EditImageJsonBody,
    openai::images::EditImageMultipartForm
);

macro_rules! video_request {
    ($($body:ty),*) => {$(
        impl Observe for $body {
            fn observe(&self, m: &mut Meter) {
                let r = &mut m.usage.request;
                r.model = self.model.clone();
                r.seconds = wire_name(&self.seconds).and_then(|s| s.parse().ok());
                r.size = wire_name(&self.size);
            }
        }
    )*}
}

video_request!(
    openai::video::NativeCreateVideoRequestBody,
    openai::video::NativeCreateVideoMultipartForm
);

impl Observe for gemini::video::PredictLongRunningRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.video_parameters(self.parameters.as_ref());
    }
}

impl Observe for openai::embeddings::CreateEmbeddingRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.model = Some(self.model.clone());
        m.usage.request.dimensions = self.dimensions.and_then(|n| n.try_into().ok());
    }
}

impl Observe for gemini::embeddings::EmbedContentRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.dimensions = self.output_dimensionality.and_then(|n| n.try_into().ok());
    }
}

impl Observe for gemini::embeddings::BatchEmbedContentsRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request.count = Some(self.requests.len() as u64);
    }
}
