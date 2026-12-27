//! The stored vocabularies, for the operator.
use super::{
    HubVocabulary, TokenizerConfig, TokenizerManager, VocabularySource,
    catalog::{self, DOWNLOADS, UPLOADS},
    download::{self, Entry, MAX_BYTES},
    token::{self, Token},
};
use crate::management::ManagementError;
use bytes::Bytes;
use gyrcora_file::ErrorKind;
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, ManagementError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum VocabularyKind {
    Download,
    Upload,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Vocabulary {
    pub kind: VocabularyKind,
    pub id: String,
    /// None for a download whose origin was not recorded.
    pub source: Option<VocabularySource>,
    pub bytes: u64,
    pub stored_at_ms: Option<i64>,
    /// A file of an endpoint that is no longer configured is not in use.
    pub current: bool,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VocabularyDownload {
    pub repo: String,
    pub revision: String,
    pub filename: String,
    pub received: u64,
    pub total: Option<u64>,
    /// Set once the download has failed.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Vocabularies {
    pub stored: Vec<Vocabulary>,
    pub downloads: Vec<VocabularyDownload>,
    /// The endpoint an access token is stored for. The token is never returned.
    pub token_endpoint: Option<String>,
}

fn invalid(field: impl Into<String>, reason: &str) -> ManagementError {
    ManagementError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn failed(error: impl std::fmt::Display) -> ManagementError {
    tracing::warn!(%error, "tokenizer storage failed");
    ManagementError::Unavailable
}

impl TokenizerManager {
    fn downloads(&self) -> Result<&Arc<super::Downloads>> {
        self.0.as_ref().ok_or(ManagementError::Unavailable)
    }

    pub async fn vocabularies(&self) -> Result<Vocabularies> {
        let this = self.downloads()?;
        let mut stored = Vec::new();
        for (prefix, kind) in [
            (UPLOADS, VocabularyKind::Upload),
            (DOWNLOADS, VocabularyKind::Download),
        ] {
            let files = match this.cache.storage.list(prefix).await {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                result => result.map_err(failed)?,
            };
            for file in files {
                let Some(id) = file
                    .path()
                    .strip_prefix(prefix)
                    .and_then(|name| name.strip_suffix(".json"))
                else {
                    continue;
                };
                let source = match kind {
                    VocabularyKind::Upload => {
                        Some(VocabularySource::Upload(super::UploadedVocabulary {
                            upload: id.to_owned(),
                        }))
                    }
                    VocabularyKind::Download => self.origin(file.path()).await?,
                };
                let meta = match this.cache.storage.stat(file.path()).await {
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    result => result.map_err(failed)?,
                };
                let current = source
                    .as_ref()
                    .is_none_or(|source| source.target(&this.endpoint).key == file.path());
                stored.push(Vocabulary {
                    kind,
                    id: id.to_owned(),
                    source,
                    bytes: meta.content_length(),
                    stored_at_ms: meta
                        .last_modified()
                        .map(SystemTime::from)
                        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                        .map(|at| at.as_millis() as i64),
                    current,
                });
            }
        }
        let downloads = this
            .cache
            .transfers()
            .values()
            .map(|transfer| VocabularyDownload {
                repo: transfer.remote.repo.clone(),
                revision: transfer.remote.revision.clone(),
                filename: transfer.remote.filename.clone(),
                received: transfer.received,
                total: transfer.total,
                error: transfer.error.clone(),
            })
            .collect();
        let token = match &this.cache.seal {
            Some(seal) => token::read(&this.cache.storage, seal.as_ref())
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "tokenizer access token unusable");
                    None
                }),
            None => None,
        };
        Ok(Vocabularies {
            stored,
            downloads,
            token_endpoint: token.map(|token| token.endpoint),
        })
    }

    async fn origin(&self, key: &str) -> Result<Option<VocabularySource>> {
        let storage = &self.downloads()?.cache.storage;
        match storage.read(&download::origin_key(key)).await {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes.to_vec())
                .ok()
                .map(VocabularySource::Repository)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    /// Start a download in the background. Its state is in `vocabularies`.
    pub fn download(&self, source: &HubVocabulary) -> Result<()> {
        let this = self.downloads()?;
        if !source.valid() {
            return Err(invalid(
                "repo",
                "expected a repository, revision and file name",
            ));
        }
        let target = source.target(&this.endpoint);
        if !this.cache.begin(&target) {
            return Err(ManagementError::Conflict {
                reason: "this vocabulary is already being downloaded".into(),
            });
        }
        let entry = match this.entries.get(&target) {
            Some(entry) => entry.clone(),
            None => Arc::new(Entry::new(target)),
        };
        let this = this.clone();
        tokio::spawn(async move {
            if let Err(error) = this.cache.download(&entry, &this.endpoint).await {
                tracing::warn!(key = %entry.target.key, %error, "vocabulary download failed");
            }
        });
        Ok(())
    }

    /// A name is used once, so gateways sharing the storage never disagree.
    pub async fn upload(&self, name: &str, bytes: Bytes) -> Result<()> {
        let this = self.downloads()?;
        if !catalog::valid_name(name) {
            return Err(invalid(
                "name",
                "expected 1 to 100 letters, digits, dots, dashes or underscores",
            ));
        }
        if bytes.len() > MAX_BYTES {
            return Err(invalid("content", "vocabulary exceeds 64 MiB"));
        }
        let key = format!("{UPLOADS}{name}.json");
        if this.cache.storage.exists(&key).await.map_err(failed)? {
            return Err(ManagementError::Conflict {
                reason: "there is a vocabulary with this name".into(),
            });
        }
        download::parse(bytes.clone())
            .await
            .map_err(|error| invalid("content", &format!("not a tokenizer.json file: {error}")))?;
        this.cache
            .storage
            .write(&key, bytes)
            .await
            .map_err(failed)?;
        for entry in this
            .entries
            .values()
            .filter(|entry| entry.target.key == key)
        {
            entry.forget();
        }
        Ok(())
    }

    /// A vocabulary bound by the configuration stays.
    pub async fn delete(&self, kind: VocabularyKind, id: &str) -> Result<()> {
        let this = self.downloads()?;
        if !catalog::valid_name(id) {
            return Err(ManagementError::NotFound);
        }
        let prefix = match kind {
            VocabularyKind::Download => DOWNLOADS,
            VocabularyKind::Upload => UPLOADS,
        };
        let key = format!("{prefix}{id}.json");
        if let Some((field, _)) = this
            .config
            .bound()
            .find(|(_, source)| source.target(&this.endpoint).key == key)
        {
            return Err(ManagementError::Conflict {
                reason: format!("used by {field}"),
            });
        }
        let storage = &this.cache.storage;
        if !storage.exists(&key).await.map_err(failed)? {
            return Err(ManagementError::NotFound);
        }
        storage.delete(&key).await.map_err(failed)?;
        if kind == VocabularyKind::Download {
            storage
                .delete(&download::origin_key(&key))
                .await
                .map_err(failed)?;
        }
        for entry in this
            .entries
            .values()
            .filter(|entry| entry.target.key == key)
        {
            entry.forget();
        }
        Ok(())
    }

    /// Store the token for the configured endpoint, or remove it.
    pub async fn set_token(&self, token: Option<&str>) -> Result<()> {
        let this = self.downloads()?;
        let seal = this
            .cache
            .seal
            .as_ref()
            .ok_or(ManagementError::Unavailable)?;
        let token = match token.map(str::trim) {
            Some(text) if text.is_empty() || !text.bytes().all(|b| b.is_ascii_graphic()) => {
                return Err(invalid(
                    "token",
                    "expected printable characters without spaces",
                ));
            }
            Some(text) => Some(Token {
                endpoint: this.endpoint.to_string(),
                token: text.to_owned(),
            }),
            None => None,
        };
        token::write(&this.cache.storage, seal.as_ref(), token)
            .await
            .map_err(failed)
    }

    /// Refuse sources that a new configuration cannot use.
    pub(crate) async fn check(&self, config: &TokenizerConfig) -> Result<()> {
        for (field, source) in config.bound() {
            match source {
                VocabularySource::Repository(source) if !source.valid() => {
                    return Err(invalid(field, "invalid repository, revision or file name"));
                }
                VocabularySource::Repository(_) => {}
                VocabularySource::Upload(source) => {
                    let stored = catalog::valid_name(&source.upload)
                        && match &self.0 {
                            Some(this) => {
                                let key = format!("{UPLOADS}{}.json", source.upload);
                                this.cache.storage.exists(&key).await.map_err(failed)?
                            }
                            None => false,
                        };
                    if !stored {
                        return Err(invalid(
                            field,
                            "there is no uploaded vocabulary with this name",
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}
