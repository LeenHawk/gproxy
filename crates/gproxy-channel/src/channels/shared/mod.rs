//! Code the concrete channels share. Policy stays in each channel; these
//! modules only execute what a channel asks for.
//!
//! None of them reads usage: the host reads it from the standard response
//! each channel shapes, and a vendor's own extra fields are that channel's
//! `UsageExtras`.

/// AWS `vnd.amazon.eventstream` framing, for the upstreams that answer in it
/// rather than in SSE. Shared by `aws_bedrock` and `kiro`; each keeps its own
/// translator, because what a decoded payload means is not the framing's
/// business.
#[cfg(any(feature = "aws_bedrock", feature = "kiro"))]
pub(crate) mod aws_eventstream;
#[cfg(any(feature = "aws_bedrock", feature = "kiro"))]
pub(crate) mod aws_reason;
/// The magic cache strings, for the dialects that have cache breakpoints.
#[cfg(any(
    feature = "azure",
    feature = "aws_bedrock",
    feature = "claudeapi",
    feature = "claudecode",
    feature = "claudeweb",
    feature = "codex",
    feature = "custom",
    feature = "openai",
    feature = "opencode",
    feature = "openrouter",
    feature = "vercel"
))]
pub(crate) mod cache;
/// The Code Assist envelope and Google login the Gemini CLI channels share.
#[cfg(any(feature = "antigravity", feature = "geminicli"))]
pub(crate) mod code_assist;
/// Bounded ability calls and request authentication for the API-key fleet.
/// Shared by `cline`, `copilotcli`, `dashscope`, `deepseek`, `grokbuild`,
/// `kimi`, `opencode`, `openrouter` and `xai`, among others.
#[cfg(any(
    feature = "cloudflare_ai_gateway",
    feature = "commandcode",
    feature = "factory",
    feature = "trae",
    feature = "nvidia",
    feature = "cline",
    feature = "copilotcli",
    feature = "dashscope",
    feature = "deepseek",
    feature = "glm",
    feature = "minimax",
    feature = "grokbuild",
    feature = "volcengine",
    feature = "kimi",
    feature = "opencode",
    feature = "orcaterm",
    feature = "openrouter",
    feature = "vercel",
    feature = "xai"
))]
pub(crate) mod compatible;
/// Route classification, local JSON answers, synthetic ids and the binding
/// mechanics behind resource routes, for the channels that serve a vendor's
/// own service surface. Shared by `claudecode` and `codex`.
#[cfg(any(feature = "codex", feature = "claudecode"))]
pub(crate) mod services_common;
/// A timer that runs on native hosts and on Cloudflare Workers, for the
/// channels that wait between upstream retries.
#[cfg(any(
    feature = "antigravity",
    feature = "claudecode",
    feature = "geminicli",
    feature = "grokbuild",
    feature = "kimi"
))]
pub(crate) mod timer;
/// The magic tool delivery strings, for the channels that speak Gemini.
#[cfg(any(
    feature = "aistudio",
    feature = "antigravity",
    feature = "geminicli",
    feature = "playground",
    feature = "vertex",
    feature = "vertexexpress"
))]
pub(crate) mod tool_delivery;

#[cfg(feature = "claudeweb")]
pub(crate) fn browser_connection() -> gproxy_client::ConnectionConfig {
    use gproxy_client::{Backend, ConnectionConfig, EmulationConfig};

    ConnectionConfig {
        backend: Backend::Wreq,
        emulation: Some(EmulationConfig::Preset {
            profile: "chrome_149".into(),
            platform: host_platform().into(),
            http2: true,
            headers: true,
        }),
        gzip: true,
        brotli: true,
        deflate: true,
        zstd: true,
        ..ConnectionConfig::default()
    }
}

#[cfg(feature = "claudeweb")]
/// wreq-util's platform name for the host (`std::env::consts::OS`).
fn host_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    }
}

#[cfg(any(
    feature = "claudeapi",
    feature = "claudecode",
    feature = "custom",
    feature = "openrouter",
    feature = "vercel"
))]
pub(crate) mod claude_fallback;

#[cfg(any(feature = "claudeapi", feature = "vercel"))]
pub(crate) mod claude_hygiene;
/// Scaling for Anthropic's many-image dimension limit.
#[cfg(any(
    feature = "aws_bedrock",
    feature = "azure",
    feature = "claudeapi",
    feature = "claudecode",
    feature = "cloudflare_ai_gateway",
    feature = "commandcode",
    feature = "opencode",
    feature = "openrouter",
    feature = "vercel",
    feature = "vertex"
))]
pub(crate) mod claude_images;
#[cfg(any(feature = "claudeapi", feature = "claudecode"))]
pub(crate) mod claude_tool_search;

/// Vertex's full resource names and publisher-qualified ids.
#[cfg(any(feature = "vertex", feature = "vertexexpress"))]
pub(crate) mod google_model;
