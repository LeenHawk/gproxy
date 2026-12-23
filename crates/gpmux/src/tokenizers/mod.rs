//! Token counts off the async threads, with opt-in, demand-driven background loading.
mod catalog;
mod download;

pub use catalog::{TokenizerConfig, VocabularySource};
use download::{Cache, Entry};
use gpmux_file::Operator;
use gpmux_tokenizer::{CountError, Source, Tokenizer};
use std::{collections::HashMap, io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenCount {
    pub tokens: u64,
    pub source: Source,
}

/// Keep one manager per instance. The default never opens storage or a network client.
#[derive(Clone, Default)]
pub struct TokenizerManager(Option<Arc<Downloads>>);

struct Downloads {
    cache: Cache,
    models: HashMap<String, Arc<Entry>>,
}

impl TokenizerManager {
    /// Construct on the host's Tokio runtime when downloads are enabled.
    /// The same private file operator can serve other, disjoint prefixes.
    pub fn new(config: TokenizerConfig, storage: Option<Operator>) -> io::Result<Self> {
        if !config.auto_download {
            return Ok(Self::default());
        }
        let storage = storage.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "tokenizer auto-download requires file storage",
            )
        })?;
        let mut entries = HashMap::new();
        let mut models = HashMap::new();
        for (name, url) in config.sources() {
            if Tokenizer::uses_builtin(&name) {
                continue;
            }
            let entry = entries
                .entry(url)
                .or_insert_with_key(|url| Arc::new(Entry::new(url)));
            models.insert(name, entry.clone());
        }
        Ok(Self(Some(Arc::new(Downloads {
            cache: Cache::new(storage)?,
            models,
        }))))
    }

    /// A cold miss schedules work and returns the built-in encoder for this call.
    /// The first use of a built-in encoder parses it on the calling thread.
    pub fn for_model(&self, model: &str) -> Result<Tokenizer, CountError> {
        match self.downloaded(model) {
            Some(tokenizer) => Ok(tokenizer),
            None => Tokenizer::for_model(model),
        }
    }

    /// Load and encode on Tokio's blocking threads.
    pub async fn count(
        &self,
        model: &str,
        text: impl AsRef<str> + Send + 'static,
    ) -> Result<TokenCount, CountError> {
        let manager = self.clone();
        let model = model.to_owned();
        tokio::task::spawn_blocking(move || {
            let tokenizer = manager.for_model(&model)?;
            Ok(TokenCount {
                tokens: tokenizer.count(text.as_ref())?,
                source: tokenizer.source(),
            })
        })
        .await
        .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
    }

    fn downloaded(&self, model: &str) -> Option<Tokenizer> {
        let downloads = self.0.as_ref()?;
        downloads.cache.lookup(downloads.models.get(model)?)
    }
}
