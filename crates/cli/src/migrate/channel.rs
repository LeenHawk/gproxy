//! Channel settings that v4 kept in the provider's config but applied itself.
use super::{report::Report, source::Provider};
use gpmux::{channel::builtin, config};
use serde_json::Value;

/// v4 resolved the Claude fallbacks of these channels, whose upstreams do not.
const HOST_FALLBACK: [&str; 4] = ["aws_bedrock", "azure", "vertex", "vercel"];

/// Complete the connection, move out what v5 keeps on the provider itself and
/// drop what no part of it reads.
pub fn settings(
    provider: &Provider,
    target: &mut config::Provider,
    profile: &mut Value,
    report: &mut Report,
) {
    let owner = format!("provider {}", provider.name);
    let Some(channel) = builtin::catalog().find(|channel| channel.id == provider.channel) else {
        return;
    };
    let config = &mut profile["channel_config"];
    // v4 had no switch: sockets were open wherever the channel has them.
    let websocket = match provider.channel.as_str() {
        "custom" => config["dialects"].as_array().is_some_and(|dialects| {
            dialects
                .iter()
                .any(|dialect| dialect == "openai_responses_websocket")
        }),
        _ => channel.capabilities.websocket,
    };

    if let Some(config) = config.as_object_mut() {
        if let Some(strategy) = config.remove("credential_strategy") {
            match serde_json::from_value(strategy) {
                Ok(strategy) => target.credential_strategy = strategy,
                Err(error) => report.warn(format!(
                    "{owner}: its credential strategy is not carried over: {error}"
                )),
            }
        }
        config.remove("auto_refresh_models_pattern");
        if config.remove("auto_refresh_models") == Some(true.into()) {
            report.warn(format!(
                "{owner}: v4 added new upstream models by itself. v5 serves the models listed now, \
                 import later ones in the provider"
            ));
        }
        target.forward_thinking = config.remove("forward_thinking") != Some(false.into());
        if HOST_FALLBACK.contains(&channel.id) {
            for prefix in ["", "claude_"] {
                config.remove(&format!("{prefix}fallback_models"));
                let mode = config.remove(&format!("{prefix}fallback_mode"));
                if mode.is_some_and(|mode| mode != "off") {
                    report.warn(format!(
                        "{owner}: v5 does not retry refused Claude requests with a fallback model \
                         on this channel"
                    ));
                }
            }
        }
    }
    profile["websocket"] = websocket.into();
    if channel.capabilities.services {
        report.warn(format!(
            "{owner}: of the extra routes of the vendor's own client, v5 passes on those that \
             read. Set services to full in its connection to allow uploads, tasks and other changes"
        ));
    }
}
