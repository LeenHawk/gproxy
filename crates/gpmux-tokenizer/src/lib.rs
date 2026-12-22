//! Local token counting, with no network, persistence or task runtime.
//!
//! Callers select and retain a tokenizer, pass a string, and receive its token
//! count. No request parsing, message overhead or chat template is applied.

#![doc = include_str!("../README.md")]

mod error;
#[cfg(feature = "tiktoken")]
mod model;
#[cfg(feature = "huggingface")]
mod vocabulary;

pub use error::CountError;
#[cfg(feature = "huggingface")]
pub use vocabulary::Vocabulary;

/// Describes the encoder selected for a text count, independent of provider billing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Tiktoken,
    TiktokenFallback,
    Vocabulary,
    DeepSeekV4Pro,
    DeepSeekFallback,
    CharacterEstimate,
}

impl Source {
    pub fn is_fallback(self) -> bool {
        matches!(
            self,
            Self::TiktokenFallback | Self::DeepSeekFallback | Self::CharacterEstimate
        )
    }
}

/// A reusable encoder. Cloning shares the vocabulary rather than copying it.
#[derive(Clone)]
pub struct Tokenizer {
    backend: Backend,
    source: Source,
}

#[derive(Clone)]
enum Backend {
    CharacterEstimate,
    #[cfg(feature = "tiktoken")]
    Tiktoken(&'static tiktoken_rs::CoreBPE),
    #[cfg(feature = "huggingface")]
    HuggingFace(std::sync::Arc<tokenizers::Tokenizer>),
}

impl Tokenizer {
    /// Whether this model has a built-in selection that takes priority over downloads.
    pub fn uses_builtin(model: &str) -> bool {
        #[cfg(feature = "tiktoken")]
        if model::is_gpt(model) {
            return true;
        }
        cfg!(feature = "bundled-deepseek") && is_deepseek_v4_pro(model)
    }

    /// Select an offline tokenizer. No file, network or runtime access is required.
    pub fn for_model(model: &str) -> Result<Self, CountError> {
        #[cfg(feature = "tiktoken")]
        if let Some(encoder) = model::gpt_encoding(model) {
            return Ok(encoder);
        }
        #[cfg(feature = "bundled-deepseek")]
        {
            let mut encoder = Self::deepseek_v4_pro()?;
            if !is_deepseek_v4_pro(model) {
                encoder.source = Source::DeepSeekFallback;
            }
            Ok(encoder)
        }
        #[cfg(not(feature = "bundled-deepseek"))]
        {
            let _ = model;
            Ok(Self::character_estimate())
        }
    }

    pub fn source(&self) -> Source {
        self.source
    }

    /// Estimate one token per two Unicode scalar values, rounding up.
    pub fn character_estimate() -> Self {
        Self {
            backend: Backend::CharacterEstimate,
            source: Source::CharacterEstimate,
        }
    }

    #[cfg(feature = "tiktoken")]
    pub fn cl100k_base() -> Self {
        Self {
            backend: Backend::Tiktoken(tiktoken_rs::cl100k_base_singleton()),
            source: Source::Tiktoken,
        }
    }

    #[cfg(feature = "tiktoken")]
    pub fn o200k_base() -> Self {
        Self {
            backend: Backend::Tiktoken(tiktoken_rs::o200k_base_singleton()),
            source: Source::Tiktoken,
        }
    }

    /// Share a vocabulary already loaded by the caller.
    #[cfg(feature = "huggingface")]
    pub fn from_vocabulary(vocabulary: &Vocabulary) -> Self {
        Self {
            backend: Backend::HuggingFace(std::sync::Arc::clone(&vocabulary.0)),
            source: Source::Vocabulary,
        }
    }

    /// Share the bundled encoder, parsed once on first use.
    #[cfg(feature = "bundled-deepseek")]
    pub fn deepseek_v4_pro() -> Result<Self, CountError> {
        let mut encoder = Self::from_vocabulary(vocabulary::bundled()?);
        encoder.source = Source::DeepSeekV4Pro;
        Ok(encoder)
    }

    /// Count text without adding message framing or special tokens.
    pub fn count(&self, text: &str) -> Result<u64, CountError> {
        let count = match &self.backend {
            Backend::CharacterEstimate => text.chars().count().div_ceil(2),
            #[cfg(feature = "tiktoken")]
            Backend::Tiktoken(encoder) => encoder.encode_ordinary(text).len(),
            #[cfg(feature = "huggingface")]
            Backend::HuggingFace(encoder) => {
                // No special tokens, and neither the file's padding nor its
                // truncation, so the count covers exactly the text given.
                let mut options = tokenizers::EncodeOptions::no_specials();
                options.padding = tokenizers::Override::Off;
                options.truncation = tokenizers::Override::Off;
                encoder
                    .encode(text, &options)
                    .wait()
                    .map_err(|error| CountError::Encode(error.to_string()))?
                    .iter()
                    .map(tokenizers::Encoding::len)
                    .sum()
            }
        };
        Ok(count as u64)
    }
}

fn is_deepseek_v4_pro(model: &str) -> bool {
    model.eq_ignore_ascii_case("deepseek-v4-pro")
        || model.eq_ignore_ascii_case("deepseek-ai/DeepSeek-V4-Pro")
}
