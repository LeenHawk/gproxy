//! Token counts off the async threads, with opt-in, demand-driven background loading.
mod catalog;
mod download;
mod library;
mod token;

use catalog::Target;
pub use catalog::{HubVocabulary, TokenizerConfig, UploadedVocabulary, VocabularySource};
use download::{Cache, Entry};
use gyrcora_file::Operator;
use gyrcora_tokenizer::{CountError, Source, Tokenizer};
pub use library::{Vocabularies, Vocabulary, VocabularyDownload, VocabularyKind};
use std::{collections::HashMap, io, sync::Arc};
pub use token::{Seal, reseal_token};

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
    config: TokenizerConfig,
    endpoint: Arc<str>,
    entries: HashMap<Target, Arc<Entry>>,
    models: HashMap<String, Arc<Entry>>,
    default: Option<Arc<Entry>>,
}

impl TokenizerManager {
    /// Construct on the host's Tokio runtime when there is a storage.
    /// The same private file operator can serve other, disjoint prefixes.
    pub fn new(config: TokenizerConfig, storage: Option<Operator>) -> io::Result<Self> {
        Self::sealed(config, storage, None)
    }

    /// The seal protects the access token for downloads. Without it none is kept.
    pub fn sealed(
        config: TokenizerConfig,
        storage: Option<Operator>,
        seal: Option<Arc<dyn Seal>>,
    ) -> io::Result<Self> {
        match storage {
            Some(storage) => Ok(Self::build(
                Cache::new(storage, seal)?,
                config,
                &HashMap::new(),
            )),
            None if config.auto_download => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tokenizer auto-download requires file storage",
            )),
            None => Ok(Self::default()),
        }
    }

    /// The same storage and running downloads under another configuration.
    pub fn configured(&self, config: TokenizerConfig) -> Self {
        match &self.0 {
            Some(downloads) => Self::build(downloads.cache.clone(), config, &downloads.entries),
            None => Self::default(),
        }
    }

    fn build(cache: Cache, config: TokenizerConfig, known: &HashMap<Target, Arc<Entry>>) -> Self {
        let mut entries = HashMap::new();
        let mut entry = |target: Target| {
            entries
                .entry(target)
                .or_insert_with_key(|target| match known.get(target) {
                    Some(entry) => entry.clone(),
                    None => Arc::new(Entry::new(target.clone())),
                })
                .clone()
        };
        let models = config
            .sources()
            .into_iter()
            .filter(|(name, _)| !Tokenizer::uses_builtin(name))
            .map(|(name, target)| (name, entry(target)))
            .collect();
        let default = config
            .default
            .as_ref()
            .map(|source| entry(source.target(config.endpoint())));
        Self(Some(Arc::new(Downloads {
            endpoint: config.endpoint().into(),
            cache,
            config,
            entries,
            models,
            default,
        })))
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
        let entry = downloads.models.get(model).or_else(|| {
            downloads
                .default
                .as_ref()
                .filter(|_| !Tokenizer::uses_builtin(model))
        })?;
        let endpoint = downloads
            .config
            .auto_download
            .then_some(&downloads.endpoint);
        downloads.cache.lookup(entry, endpoint)
    }
}
