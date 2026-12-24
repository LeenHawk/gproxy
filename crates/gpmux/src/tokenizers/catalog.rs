//! Only explicit catalog entries can initiate downloads. Never search by input model name.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TokenizerConfig {
    pub auto_download: bool,
    /// Hugging Face Hub or a trusted compatible mirror.
    pub endpoint: Option<String>,
    pub models: BTreeMap<String, VocabularySource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VocabularySource {
    pub repo: String,
    pub revision: Option<String>,
    pub filename: Option<String>,
}

impl VocabularySource {
    pub(super) fn url(&self, endpoint: &str) -> String {
        let revision = self.revision.as_deref().unwrap_or("main");
        let filename = self.filename.as_deref().unwrap_or("tokenizer.json");
        format!("{endpoint}/{}/resolve/{revision}/{filename}", self.repo)
    }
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
    pub(super) fn sources(self) -> BTreeMap<String, String> {
        let endpoint = self
            .endpoint
            .as_deref()
            .unwrap_or("https://huggingface.co")
            .trim_end_matches('/');
        let mut sources = BTreeMap::new();
        for repo in REPOS {
            let name = repo.rsplit('/').next().unwrap();
            let url = format!("{endpoint}/{repo}/resolve/main/tokenizer.json");
            for alias in [*repo, name] {
                sources.insert(alias.into(), url.clone());
                sources.insert(alias.to_ascii_lowercase(), url.clone());
            }
        }
        for (model, source) in self.models {
            sources.insert(model, source.url(endpoint));
        }
        sources
    }
}
