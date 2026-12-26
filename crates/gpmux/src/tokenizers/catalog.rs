//! Only explicit catalog entries can initiate downloads. Never search by input model name.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TokenizerConfig {
    /// Fetch and refresh vocabularies on demand. Stored ones are used either way.
    pub auto_download: bool,
    /// Hugging Face Hub or a trusted compatible mirror.
    pub endpoint: Option<String>,
    pub models: BTreeMap<String, VocabularySource>,
    /// For models without an entry, a catalog vocabulary or a built-in encoder.
    pub default: Option<VocabularySource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum VocabularySource {
    Repository(HubVocabulary),
    Upload(UploadedVocabulary),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HubVocabulary {
    pub repo: String,
    pub revision: Option<String>,
    pub filename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UploadedVocabulary {
    /// The name given at the upload.
    pub upload: String,
}

/// Where a vocabulary is stored, and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Target {
    pub key: String,
    pub remote: Option<Remote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Remote {
    pub url: String,
    pub repo: String,
    pub revision: String,
    pub filename: String,
}

pub(super) const DOWNLOADS: &str = "tokenizers/";
pub(super) const UPLOADS: &str = "uploads/";

impl HubVocabulary {
    fn revision(&self) -> &str {
        self.revision.as_deref().unwrap_or("main")
    }

    fn filename(&self) -> &str {
        self.filename.as_deref().unwrap_or("tokenizer.json")
    }

    /// Every part is a plain relative path, so the endpoint stays in charge.
    pub(super) fn valid(&self) -> bool {
        let path = |text: &str| {
            text.len() <= 200
                && text.split('/').all(|part| {
                    !matches!(part, "" | "." | "..")
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                })
        };
        path(&self.repo) && path(self.revision()) && path(self.filename())
    }

    pub(super) fn target(&self, endpoint: &str) -> Target {
        let url = format!(
            "{endpoint}/{}/resolve/{}/{}",
            self.repo,
            self.revision(),
            self.filename()
        );
        Target {
            key: format!("{DOWNLOADS}{}.json", blake3::hash(url.as_bytes()).to_hex()),
            remote: Some(Remote {
                url,
                repo: self.repo.clone(),
                revision: self.revision().to_owned(),
                filename: self.filename().to_owned(),
            }),
        }
    }
}

impl VocabularySource {
    pub(super) fn target(&self, endpoint: &str) -> Target {
        match self {
            Self::Repository(source) => source.target(endpoint),
            Self::Upload(source) => Target {
                key: format!("{UPLOADS}{}.json", source.upload),
                remote: None,
            },
        }
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

const REPOS: &[&str] = &[
    "Qwen/Qwen3-0.6B",
    "Qwen/Qwen3-1.7B",
    "Qwen/Qwen3-4B",
    "Qwen/Qwen3-8B",
    "Qwen/Qwen3-14B",
    "Qwen/Qwen3-32B",
    "Qwen/Qwen3-30B-A3B",
    "Qwen/Qwen3-235B-A22B",
    "Qwen/Qwen3-Coder-30B-A3B-Instruct",
    "Qwen/Qwen3-Coder-480B-A35B-Instruct",
    "Qwen/Qwen3.5-27B",
    "Qwen/Qwen3.5-35B-A3B",
    "Qwen/Qwen3.5-397B-A17B",
    "zai-org/GLM-4.5",
    "zai-org/GLM-4.5-Air",
    "zai-org/GLM-4.6",
    "zai-org/GLM-4.7",
    "zai-org/GLM-4.7-Flash",
    "zai-org/GLM-5",
    "zai-org/GLM-5.1",
];

impl TokenizerConfig {
    pub(super) fn endpoint(&self) -> &str {
        self.endpoint
            .as_deref()
            .unwrap_or("https://huggingface.co")
            .trim_end_matches('/')
    }

    pub(super) fn sources(&self) -> BTreeMap<String, Target> {
        let endpoint = self.endpoint();
        let mut sources = BTreeMap::new();
        for repo in REPOS {
            let name = repo.rsplit('/').next().unwrap();
            let target = HubVocabulary {
                repo: (*repo).into(),
                revision: None,
                filename: None,
            }
            .target(endpoint);
            for alias in [*repo, name] {
                sources.insert(alias.into(), target.clone());
                sources.insert(alias.to_ascii_lowercase(), target.clone());
            }
        }
        for (model, source) in &self.models {
            sources.insert(model.clone(), source.target(endpoint));
        }
        sources
    }

    /// Bound sources by the field that names them.
    pub(super) fn bound(&self) -> impl Iterator<Item = (String, &VocabularySource)> {
        let models = self.models.iter();
        models
            .map(|(model, source)| (format!("tokenizers.models.{model}"), source))
            .chain(
                self.default
                    .iter()
                    .map(|source| ("tokenizers.default".to_owned(), source)),
            )
    }
}
