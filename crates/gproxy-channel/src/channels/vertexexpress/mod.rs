//! Google Vertex AI Express mode: the same Gemini models as `vertex`, reached
//! with an API key instead of a Google Cloud identity.
//!
//! Express mode is a separate channel rather than an authentication mode of
//! [`super::vertex`] on purpose. The two share a Gemini request body and a
//! host name, and nothing else: express mode has no project-scoped paths, so
//! its methods sit outside the `projects/{p}/locations/{l}` hierarchy
//! entirely; it serves only Google's own publisher, so there is no Anthropic
//! or OpenAI-compatible surface; and its provider form needs no project. See `design/channels.md`.
//!
//! Wire facts, from Google's Vertex AI Express mode reference and from the v3
//! channel this replaces (`crates/gproxy-channels/src/vertexexpress/` on
//! `main`):
//!
//! - Default origin `https://aiplatform.googleapis.com`; an optional `location`
//!   selects `https://{location}-aiplatform.googleapis.com` unless it is `global`.
//!   Credential metadata overrides secret location, then provider config.
//!   Explicit base URLs and endpoint overrides retain their precedence.
//! - Methods are `/v1/publishers/google/models/{model}:{verb}` for
//!   `generateContent`, `streamGenerateContent` and `countTokens`.
//! - The key travels as the `key` query parameter. It is never put in a
//!   header here, and an `endpoint_override` that already embeds a `key` is
//!   refused rather than silently sending two.
//!
//! - Express mode has no model directory; `ListModels` and `GetModel` are
//!   answered locally from [`models::MODELS`].
//!
//! Nothing here impersonates a vendor client, so there is no `ChannelHeaders`
//! set and no `default_connection`.

mod endpoint;
pub mod models;
mod request;

pub const ID: &str = "vertexexpress";

/// Stateless: one instance serves every Vertex Express provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct VertexExpress;
