use crate::{Meter, Metric::*, Observe};
use gyrcora_protocol::{
    Dialect,
    gemini::{content::Modality, count_tokens::ModalityTokenCount, embeddings as google},
    openai::embeddings,
};
use serde::{Deserialize, Deserializer};

impl Meter {
    pub(crate) fn embedding<'de, D: Deserializer<'de>>(&mut self, de: D) -> Result<(), D::Error> {
        // Never materialize the vector arrays.
        if self.operation.dialect() == Dialect::Gemini {
            #[derive(Deserialize)]
            struct Reply {
                #[serde(alias = "usageMetadata")]
                usage_metadata: Option<google::EmbeddingUsageMetadata>,
            }
            if let Some(u) = Reply::deserialize(de)?.usage_metadata {
                u.observe(self);
            }
        } else {
            #[derive(Deserialize)]
            struct Reply {
                model: Option<String>,
                usage: Option<Usage>,
            }
            #[derive(Deserialize)]
            struct Usage {
                prompt_tokens: i64,
            }
            let r = Reply::deserialize(de)?;
            self.usage.response_model = r.model;
            self.set(InputTokens, r.usage.map(|u| u.prompt_tokens));
        }
        Ok(())
    }

    pub(crate) fn modalities(&mut self, details: Option<&[ModalityTokenCount]>, input: bool) {
        for detail in details.unwrap_or_default() {
            let metric = match (&detail.modality, input) {
                (Some(Modality::Image), true) => ImageInputTokens,
                (Some(Modality::Image), false) => ImageOutputTokens,
                (Some(Modality::Audio), true) => AudioInputTokens,
                (Some(Modality::Audio), false) => AudioOutputTokens,
                (Some(Modality::Video), true) => VideoInputTokens,
                (Some(Modality::Video), false) => VideoOutputTokens,
                _ => continue,
            };
            self.set(metric, detail.token_count);
        }
    }

    pub(crate) fn cached_media(&mut self, details: Option<&[ModalityTokenCount]>) {
        for detail in details.unwrap_or_default() {
            let metric = match detail.modality {
                Some(Modality::Audio) => CachedAudioInputTokens,
                Some(Modality::Image) => CachedImageInputTokens,
                _ => continue,
            };
            self.set(metric, detail.token_count);
        }
    }
}

impl Observe for embeddings::CreateEmbeddingResponseBody {
    fn observe(&self, m: &mut Meter) {
        m.model(Some(&self.model));
        m.set(InputTokens, Some(self.usage.prompt_tokens));
    }
}

impl Observe for google::EmbeddingUsageMetadata {
    fn observe(&self, m: &mut Meter) {
        m.set(InputTokens, self.prompt_token_count);
        m.modalities(self.prompt_token_details.as_deref(), true);
    }
}

impl Observe for google::EmbedContentResponseBody {
    fn observe(&self, m: &mut Meter) {
        if let Some(u) = &self.usage_metadata {
            u.observe(m);
        }
    }
}

impl Observe for google::BatchEmbedContentsResponseBody {
    fn observe(&self, m: &mut Meter) {
        if let Some(u) = &self.usage_metadata {
            u.observe(m);
        }
    }
}
