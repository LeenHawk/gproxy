//! Synchronous lookups with opt-in, demand-driven background loading.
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
    pub fn for_model(&self, model: &str) -> Result<Tokenizer, CountError> {
        if let Some(downloads) = &self.0
            && let Some(entry) = downloads.models.get(model)
            && let Some(tokenizer) = downloads.cache.lookup(entry)
        {
            return Ok(tokenizer);
        }
        Tokenizer::for_model(model)
    }

    pub fn count(&self, model: &str, text: &str) -> Result<TokenCount, CountError> {
        let tokenizer = self.for_model(model)?;
        Ok(TokenCount {
            tokens: tokenizer.count(text)?,
            source: tokenizer.source(),
        })
    }
}
