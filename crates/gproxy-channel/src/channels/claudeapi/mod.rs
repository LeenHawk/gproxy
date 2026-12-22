//! Anthropic's first-party API at `api.anthropic.com`, paid for with an
//! Anthropic API key.
//!
//! Wire facts follow the v3 channel (`crates/gproxy-channels/src/claudeapi`
//! and `shared/claude/*` on `main`) and Anthropic's API reference. The key
//! travels in `x-api-key` with `anthropic-version: 2026-10-21`; the routes are
//! `/v1/models`, `/v1/models/{model}`, `/v1/messages`,
//! `/v1/messages/count_tokens`, `/v1/files` and file item/content routes,
//! and, on the OpenAI SDK compatibility layer,
//! `/v1/chat/completions`. The channel picks the route from the operation
//! rather than from the client's path, which is what `custom` cannot do.
//!
//! Three body behaviours come with the Messages route. Sampling parameters
//! are refused by models that do not accept them, and by every model while
//! extended thinking is on, so they are removed unless the model is known to
//! tolerate them. A trailing assistant text turn is a prefill, which the same
//! newer models reject, so it becomes a user turn for them. Two features are
//! requested through `anthropic-beta` rather than through the body, and the
//! body is what says they are wanted: `speed: "fast"` and
//! `thinking.display: "updates"` or `"titles"`. Server-side fallback is configuration, not
//! a client concern, so `config.fallback_mode` decides whether a `fallbacks`
//! field and its beta are added to a request that has none.
//!
//! Account quota has two sources. Every reply carries
//! `anthropic-ratelimit-{requests,tokens,input-tokens,output-tokens}-*`, and
//! the organization's daily spend is at `/v1/organizations/cost_report`,
//! which needs an Admin key; `secret.quota_api_key` holds it when the
//! inference key is not one.
//!
//! The credential is `{"api_key": "...", "quota_api_key": "...",
//! "workspace_id": "..."}`. A key that is not scoped to one workspace must
//! send `anthropic-workspace-id`; `workspace_id` sets it per key, ahead of a
//! provider-wide `headers.anthropic-workspace-id`, and `allowed_headers` can
//! explicitly delegate that choice to the caller. There is no login and no
//! client fingerprint to impersonate, so `default_connection` stays `None`
//! and the host's own profile decides.
//!
//! A second credential type, `federation`, authenticates as a service
//! account through Workload Identity Federation: a P-256 key pair whose
//! signed JWT is exchanged at `/v1/oauth/token` for a short-lived token sent
//! as `Authorization: Bearer`, renewed through `CredentialRefresh`. See
//! [`federation`]. Such a token is scoped to one workspace by the exchange,
//! so `anthropic-workspace-id` is not sent with it, and it cannot read the
//! cost report, which still needs `quota_api_key`.

mod config;
mod federation;
use crate::channels::shared::claude_hygiene as hygiene;
mod quota;
mod request;

pub use config::{
    ANTHROPIC_VERSION, ClaudeapiConfig, DEFAULT_BASE_URL, FallbackMode, ID, QUOTA_DEFAULT_BASE_URL,
};
pub use federation::{FEDERATION_KIND, METADATA_KEY as FEDERATION_METADATA_KEY};
pub use request::CLIENT_HEADERS;

#[derive(Debug, Default, Clone, Copy)]
pub struct Claudeapi;
