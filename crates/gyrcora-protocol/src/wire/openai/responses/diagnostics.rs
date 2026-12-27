//! Responses prompt-cache diagnostics (September 2026 API reference).
use crate::Rest;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum PromptCacheDiagnostics {
    CacheMiss(CacheMiss),
    CacheHit(DiagnosticOutcome),
    ComparisonResponseNotFound(DiagnosticOutcome),
    Unavailable(DiagnosticOutcome),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CacheMiss {
    pub cache_missed_tokens: i64,
    pub reason: CacheMissReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison_reusable_tokens: Option<i64> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiagnosticOutcome {
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum CacheMissReason {
    ModelChanged,
    PromptCacheKeyChanged,
    ServiceTierChanged,
    ToolsChanged,
    TextFormatChanged,
    ReasoningEffortChanged,
    VerbosityChanged,
    ContextCompacted,
    InputChanged,
}
