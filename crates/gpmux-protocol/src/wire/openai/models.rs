use serde::{Deserialize, Serialize};

use crate::Rest;

/// Query/path request shapes for `GET /models` and `GET /models/{model}`.
// Source: `upstream_docs/openai/docs/List models.md` and `Retrieve model.md`.
// Extended catalog fields follow `samples/codex/codex-rs/protocol/src/openai_models.rs`.
pub type ListModelsRequest = crate::WireRequest<()>;

/// Query parameters of `GET /models`. Sending any of them is how a client
/// asks for a paged list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListModelsQuery {
    /// The previous page's `last_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String> = None,
    /// 1 through 10000; the upstream default is 10000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64> = None,
    /// By creation time; the upstream default is `desc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<ListOrder> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ListOrder {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ListObject {
    #[default]
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(feature = "exhaustive"), non_exhaustive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ModelObject {
    Model,
}

pub type GetModelRequest = crate::WireRequest<()>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListModelsResponseBody {
    #[serde(default)]
    pub data: Vec<Model>,
    #[serde(default)]
    pub object: ListObject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<Model>> = None,
    /// `first_id`, `last_id` and `has_more` are only present on a paged list.
    #[serde(
        default,
        deserialize_with = "super::chat::content::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub first_id: Option<Option<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool> = None,
    #[serde(
        default,
        deserialize_with = "super::chat::content::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_id: Option<Option<String>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

pub type ListModelsResponse = crate::WireResponse<ListModelsResponseBody>;
pub type GetModelResponse = crate::WireResponse<Model>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Model {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String> = None,
    /// Some compatible catalogs do not report a creation timestamp.

    #[cfg_attr(feature = "schema", schemars(extend("x-gproxy-required" = true)))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,

    #[cfg_attr(feature = "schema", schemars(extend("x-gproxy-required" = true)))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<ModelObject>,

    #[cfg_attr(feature = "schema", schemars(extend("x-gproxy-required" = true)))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    /// Announced shutdown date (`YYYY-MM-DD`); explicit `null` when none is announced.
    #[serde(
        default,
        deserialize_with = "super::chat::content::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub shutdown_date: Option<Option<String>> = None,

    // GPROXY model extensions, matching the v3 OpenAI model contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_window: Option<u64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_supported: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_modalities: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_modalities: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_parameters: Option<Vec<String>> = None,
    #[serde(
        default,
        deserialize_with = "reasoning_levels",
        skip_serializing_if = "Option::is_none"
    )]
    pub supported_reasoning_levels: Option<Vec<ModelReasoningLevel>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reasoning_level: Option<ModelReasoningEffort> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tiers: Option<Vec<ModelServiceTier>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_service_tier: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_methods: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_actions: Option<Vec<String>> = None,

    // Codex model catalog extensions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardian: Option<GuardianModelPolicy> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_type: Option<ConfigShellToolType> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<ModelVisibility> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_in_api: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_speed_tiers: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_access_programs: Option<ModelAccessPrograms> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability_nux: Option<ModelAvailabilityNux> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<ModelInfoUpgrade> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_messages: Option<ModelMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_catalog_layout: Option<SkillCatalogLayout> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_skill_tools: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_skill_tool_descriptions: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_skills_usage_instructions: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_plugin_usage_instructions: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_apps_usage_instructions: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_reasoning_summary_parameter: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reasoning_summary: Option<ModelReasoningSummary> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_verbosity: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_verbosity: Option<super::responses::TextVerbosity> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_patch_tool_type: Option<ApplyPatchToolType> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search_tool_type: Option<WebSearchToolType> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search_provider: Option<WebSearchProvider> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncation_policy: Option<TruncationPolicyConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_image_detail_original: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_token_limit: Option<i64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comp_hash: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_context_window_percent: Option<i64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experimental_supported_tools: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_search_tool: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_message_user_tools: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_environment_context: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_experimental_context: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_responses_lite: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_reasoning_effort_updates: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_repl_auto_review_required: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_repl_disabled: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_review_model_override: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_specialty: Option<String> = None,
    #[serde(
        default,
        deserialize_with = "optional_selector",
        skip_serializing_if = "Option::is_none"
    )]
    pub tool_mode: Option<ToolMode> = None,
    #[serde(
        default,
        deserialize_with = "optional_selector",
        skip_serializing_if = "Option::is_none"
    )]
    pub multi_agent_version: Option<MultiAgentVersion> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_agent_reasoning_effort: Option<ModelReasoningEffort> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_agent_tools_in_code_mode: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_mode_all_tools_schema: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compress_skill_paths: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pathless_host_skills: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_instructions: Option<String> = None,
    // Fields also advertised by the bundled Codex catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_websockets: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_parallel_tool_calls: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_reasoning_summaries: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_sandboxed_review: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_only_codex_cloud_agent_orchestrator: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_only_chatgpt_workspace_executor: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_in_plans: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimal_client_version: Option<ClientVersion> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelReasoningLevel {
    pub effort: ModelReasoningEffort,
    pub description: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelServiceTier {
    pub id: String,
    pub name: String,
    pub description: String,
}

fn reasoning_levels<'de, D>(deserializer: D) -> Result<Option<Vec<ModelReasoningLevel>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Level {
        Preset(ModelReasoningLevel),
        Effort(ModelReasoningEffort),
    }
    Ok(
        Option::<Vec<Level>>::deserialize(deserializer)?.map(|levels| {
            levels
                .into_iter()
                .map(|level| match level {
                    Level::Preset(preset) => preset,
                    Level::Effort(effort) => ModelReasoningLevel {
                        effort,
                        description: String::new(),
                    },
                })
                .collect()
        }),
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub async_compaction: Option<AsyncCompactionMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_turn_budget: Option<PersistentTurnBudget> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<AppsMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<PluginMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_filter_guidance: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_instructions: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_template: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_variables: Option<ModelInstructionsVariables> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<ApprovalMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaboration_modes: Option<CollaborationModeMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_review: Option<AutoReviewMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PermissionMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_agent: Option<MultiAgentMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<ModelTokenBudgetConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardian_v2: Option<GuardianV2ModelConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation_policies: Option<ConfirmationPolicies> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

/// Developer messages framing the items appended after an async compaction
/// summary's snapshot (`openai_models.rs` `AsyncCompactionMessages`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AsyncCompactionMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_suffix: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_suffix: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

/// Time budget for one root Persistent turn (`openai_models.rs`
/// `PersistentTurnBudget`); `{{ deadline }}` in the template expands to a UTC
/// timestamp on the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PersistentTurnBudget {
    pub instructions: String,
    pub deadline_template: String,
    pub budget_seconds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_interval_seconds: Option<u32> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConfirmationPolicies {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_use: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_use: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<NotesToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_management: Option<ContextManagementToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incremental_tools: Option<IncrementalToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub functions_namespace_functions_description_prefixes:
        Option<std::collections::BTreeMap<String, String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_prefix_budget_bytes: Option<u64> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indirect_description_prefixes: Option<IndirectDescriptionPrefixes> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_user_message_async: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_message_to_user_async: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_agent: Option<MultiAgentToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_mode: Option<CodeModeToolMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_resources: Option<McpResourceToolMessages> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IndirectDescriptionPrefixes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespaces: Option<std::collections::BTreeMap<String, String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin_tool_namespaces: Option<std::collections::BTreeMap<String, String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<std::collections::BTreeMap<String, String>> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MultiAgentToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_agent: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_message: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followup_task: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_agent: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_agent: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_agent: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_agents: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_channel: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub get_channels: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_threads: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_posts: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_thread: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_post: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscribe: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsubscribe: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<ToolMessage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct McpResourceToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_mcp_resources: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_mcp_resource_templates: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_mcp_resource: Option<ToolMessage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CodeModeToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_nested_tools_guidance: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_typescript_preamble: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelTokenBudgetConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub use_history_notes_extension: bool,
    pub reminder_threshold_tokens: i64,
    pub reminder_message_template: String,
    pub guidance_message: String,
    pub auto_compact_fallback_prompt: String,
    pub auto_compact_fallback_buffer_tokens: i64,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovalMessages {
    #[serde(
        default,
        alias = "request_permissions_tool",
        skip_serializing_if = "Option::is_none"
    )]
    pub request_permissions: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_review_suffix: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granular: Option<GranularApprovalMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_request: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_request_auto_review: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub never: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unless_trusted: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CollaborationModeMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AutoReviewMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny_threshold_basis_points: Option<u16> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_template: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_repl_policy: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_instructions: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_instructions: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PermissionMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_prefixes: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_command_prefix_saved: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable_root: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable_roots: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted_paths: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denied_reads: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub danger_full_access: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_write: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MultiAgentMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<MultiAgentRoleMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<MultiAgentModeMessages> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MultiAgentRoleMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MultiAgentModeMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proactive: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint_text: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelInstructionsVariables {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality_default: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality_friendly: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality_pragmatic: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelInfoUpgrade {
    pub model: String,
    pub migration_markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement_at: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelAvailabilityNux {
    pub message: String,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GuardianModelPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_use: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_changes: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_tools: Option<GuardianReviewMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unscored_action: Option<GuardianUnscoredAction> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_cua_call: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxed_exec_commands: Option<bool> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GuardianV2ModelConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub async_classifier_mode: Option<AsyncClassifierMode> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub async_classifier_conversation_token_limit: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_instructions: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_threshold_basis_points: Option<u16> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_call_lag: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ModelReasoningEffort> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<GuardianV2TranscriptModelConfig> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_action_tokens: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_classifier_instruction_tokens: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reuse_parent_compaction: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parent_compaction_tokens: Option<usize> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GuardianV2TranscriptModelConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<String>> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_images: Option<bool> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_message_entry_tokens: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_entry_tokens: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_message_transcript_tokens: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_transcript_tokens: Option<usize> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_recent_non_user_entries: Option<usize> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelAccessPrograms {
    #[serde(deserialize_with = "known_cyber_programs")]
    pub cyber: Vec<CyberAccessProgram>,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ModelVisibility {
    List,
    Hide,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ConfigShellToolType {
    #[serde(alias = "default", alias = "local", alias = "shell_command")]
    UnifiedExec,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ApplyPatchToolType {
    Freeform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum WebSearchToolType {
    Text,
    TextAndImage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum TruncationMode {
    Bytes,
    Tokens,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TruncationPolicyConfig {
    pub mode: TruncationMode,
    pub limit: i64,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum SkillCatalogLayout {
    Legacy,
    Descriptions,
    DescriptionsAndNames,
    #[serde(untagged)]
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ToolMode {
    Direct,
    CodeMode,
    CodeModeOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MultiAgentVersion {
    Disabled,
    V1,
    V2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum CyberAccessProgram {
    Standard,
    DaybreakBlue,
    DaybreakRed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum GuardianReviewMode {
    Disabled,
    Synchronous,
    Adaptive,
    #[serde(untagged)]
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum GuardianUnscoredAction {
    Ignore,
    AgeScore,
    InvalidateScore,
    #[serde(untagged)]
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum AsyncClassifierMode {
    Snapshot,
    Conversation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ModelReasoningSummary {
    Auto,
    Concise,
    Detailed,
    None,
}

fn optional_selector<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(Option::<String>::deserialize(deserializer)?
        .and_then(|value| serde_json::from_value(serde_json::Value::String(value)).ok()))
}

fn known_cyber_programs<'de, D>(deserializer: D) -> Result<Vec<CyberAccessProgram>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Vec::<String>::deserialize(deserializer)?
        .into_iter()
        .filter_map(|value| serde_json::from_value(serde_json::Value::String(value)).ok())
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ClientVersion {
    Text(String),
    Components([u32; 3]),
}

/// Catalog effort choices include CLI modes such as Ultra and Persistent;
/// they are distinct from the Responses request's reasoning-effort parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ModelReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
    Persistent,
    #[serde(untagged)]
    Custom(String),
}

// Model-owned presentation text follows the current Codex catalog. Preserve
// literal values; validation and rendering remain with the consuming client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppsMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_instructions: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HistoryToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_description: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_windows: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_items: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_item: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_contents: Option<ToolMessage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NotesToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_description: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_files_by_prefix: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_file: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_contents: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_to_file: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_file: Option<ToolMessage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContextManagementToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_context: Option<ToolMessage> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub get_context_remaining: Option<ToolMessage> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IncrementalToolMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_update_hint: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_tools_header: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_namespaces_header: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_tools_exec_header: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_tools_search_header: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_instructions_prefix: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_instructions_cleared: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_tools_update_hint: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_tools_removed_definitions_header: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GranularApprovalMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompted_categories: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_categories: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

/// Codex catalog preference for hosted search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum WebSearchProvider {
    Standalone,
    SearchMcp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generic: Option<GenericPluginMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<SelectedPluginMessages> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendations: Option<PluginRecommendationMessages> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GenericPluginMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_instructions: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SelectedPluginMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_tools: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_namespace: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closing: Option<String> = None,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginRecommendationMessages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String> = None,
    #[serde(default, flatten, skip_serializing_if = "crate::Rest::is_empty")]
    pub rest: Rest = Rest::new(),
}
