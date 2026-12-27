//! Remote MCP servers that the provider connects to. The client gave their
//! credentials to one provider, so a server that needs any is left out, and nothing
//! of a connection appears in a report. The gateway never contacts a server.
use super::{
    Result,
    controls::{claude_cache, lose},
    fields::{Fields, Path, put},
    names,
    tools::tool,
};
use crate::generation::Report;
use gyrcora_ir::generation::{Approval, Execution, Tool, ToolKind};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use url::{Host, Url};

const TOOLS: &str = "tools.mcp";
/// The first Messages version with a separate toolset per server.
pub(crate) const BETA: &str = "mcp-client-2025-11-20";

/// Whether another provider can open the address and learns no secret from it.
fn is_public(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    let Some(Host::Domain(host)) = url.host() else {
        return false;
    };
    let host = host.trim_end_matches('.');
    let Some((_, top)) = host.rsplit_once('.') else {
        return false;
    };
    let internal = matches!(
        top,
        "local" | "localhost" | "internal" | "intranet" | "lan" | "home" | "corp" | "private"
    ) || host.ends_with(".home.arpa");
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && !internal
        && !host.split('.').any(is_secret)
        && !url.path().split('/').any(is_secret)
}

/// Services that hand out personal addresses put a random key in the path or in a
/// host label. Readable names do not mix letters and digits over this length.
fn is_secret(segment: &str) -> bool {
    uuid::Uuid::try_parse(segment).is_ok()
        || segment.contains(['%', '=', '@', ':'])
        || segment
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|run| {
                run.len() >= 32
                    || (run.len() >= 16
                        && run.bytes().any(|byte| byte.is_ascii_digit())
                        && run.bytes().any(|byte| byte.is_ascii_alphabetic()))
            })
}

fn left_out(reason: &'static str, report: &mut Report) {
    report.loss(TOOLS, reason);
}

/// `None` when the server has to be left out.
fn address(url: Option<String>, report: &mut Report) -> Option<String> {
    let url = url.filter(|url| is_public(url));
    lose(
        url.is_none(),
        TOOLS,
        "only a public HTTPS address without a key can be given to another provider",
        report,
    );
    url
}

/// Claude names the tools of a server in `mcp_toolset` and its address in
/// `mcp_servers`. [`connect`] joins them.
pub(super) fn decode_toolset(fields: &mut Fields<'_>, report: &mut Report) -> Result<Tool> {
    let server: String = fields.required("mcp_server_name")?;
    let flag = |config: Option<&Value>, name: &str| config.and_then(|c| c[name].as_bool());
    let default = fields.take("default_config");
    let enabled = flag(default.as_ref(), "enabled").unwrap_or(true);
    let deferred = flag(default.as_ref(), "defer_loading").unwrap_or(false);
    let configs = match fields.take("configs") {
        Some(Value::Object(configs)) => configs,
        _ => Map::new(),
    };
    let listed = fields.take("tools");
    let is_enabled = |name: &str| flag(configs.get(name), "enabled").unwrap_or(enabled);
    let allowed_tools: Option<Vec<String>> = if let Some(listed) = listed {
        report.loss(
            "tools.mcp.tools",
            "the target reads the definitions from the server, only the names are kept",
        );
        let names = listed.as_array().into_iter().flatten();
        let names = names.filter_map(|tool| tool["name"].as_str());
        Some(
            names
                .filter(|name| is_enabled(name))
                .map(Into::into)
                .collect(),
        )
    } else if !enabled {
        let names = configs.keys().filter(|name| is_enabled(name));
        Some(names.cloned().collect())
    } else if configs.keys().all(|name| is_enabled(name)) {
        None
    } else {
        left_out(
            "the target can only list allowed tools, so blocked ones would be opened",
            report,
        );
        Some(Vec::new())
    };
    let own = |name: &String| flag(configs.get(name), "defer_loading").unwrap_or(deferred);
    // The allowed tools are all there is, so they decide for the server.
    let (deferred, mixed) = match &allowed_tools {
        Some(names) => {
            let any = names.iter().any(own);
            (any, names.iter().any(|name| own(name) != any))
        }
        None => (deferred, configs.keys().any(|name| own(name) != deferred)),
    };
    lose(
        mixed,
        "tools.defer_loading",
        "a server is deferred as a whole",
        report,
    );
    let mut out = tool(
        server.clone(),
        ToolKind::Mcp {
            server,
            url: None,
            allowed_tools,
            // Messages runs every enabled tool without asking.
            approval: Approval::Never,
        },
        Execution::Server,
    );
    out.defer_loading = deferred.then_some(true);
    Ok(out)
}

/// Gives the declared toolsets their addresses. Those without a usable one or without
/// any allowed tool are removed. Older requests have no toolsets and configure the
/// tools on the server.
pub(super) fn connect<'a>(
    servers: Vec<Value>,
    at: &Path<'_>,
    tools: &mut Vec<Tool>,
    added: impl Iterator<Item = &'a mut Vec<Tool>>,
    report: &mut Report,
) -> Result<()> {
    struct Server {
        url: Option<String>,
        allowed_tools: Option<Vec<String>>,
    }
    let mut known = HashMap::with_capacity(servers.len());
    let has_toolset = |tools: &[Tool]| {
        tools
            .iter()
            .any(|tool| matches!(tool.kind, ToolKind::Mcp { .. }))
    };
    let mut lists: Vec<_> = added.collect();
    let older = !has_toolset(tools) && !lists.iter().any(|tools| has_toolset(tools));
    for (index, server) in servers.into_iter().enumerate() {
        let at = at.index(index);
        let mut server = Fields::new(server, &at)?;
        server.take("type");
        let name: String = server.required("name")?;
        let url: String = server.required("url")?;
        let url = if server.take("authorization_token").is_some() {
            left_out(
                "the server needs a credential, which stays with the provider it was meant for",
                report,
            );
            None
        } else {
            address(Some(url), report)
        };
        let mut enabled = true;
        let mut allowed_tools = None;
        if let Some(config) = server.take("tool_configuration") {
            let at = at.key("tool_configuration");
            let mut config = Fields::new(config, &at)?;
            enabled = config.get("enabled")?.unwrap_or(true);
            allowed_tools = config.get("allowed_tools")?;
            config.finish(report);
        }
        server.finish(report);
        if !enabled {
            continue;
        }
        if older && url.is_some() {
            let kind = ToolKind::Mcp {
                server: name.clone(),
                url: None,
                allowed_tools: None,
                approval: Approval::Never,
            };
            tools.push(tool(name.clone(), kind, Execution::Server));
        }
        known.insert(name, Server { url, allowed_tools });
    }
    lists.push(tools);
    for list in lists {
        list.retain_mut(|tool| {
            let ToolKind::Mcp {
                server,
                url,
                allowed_tools,
                ..
            } = &mut tool.kind
            else {
                return true;
            };
            let Some(known) = known.get(server) else {
                left_out("the toolset names a server that is not connected", report);
                return false;
            };
            // Its own loss is already reported.
            url.clone_from(&known.url);
            if let Some(limit) = &known.allowed_tools {
                narrow(allowed_tools, limit);
            }
            url.is_some() && allowed_tools.as_ref().is_none_or(|names| !names.is_empty())
        });
    }
    Ok(())
}

fn narrow(allowed: &mut Option<Vec<String>>, limit: &[String]) {
    match allowed {
        Some(allowed) => allowed.retain(|name| limit.contains(name)),
        None => *allowed = Some(limit.to_vec()),
    }
}

pub(super) fn decode_responses(
    fields: &mut Fields<'_>,
    report: &mut Report,
) -> Result<Option<Tool>> {
    let server: String = fields.required("server_label")?;
    let url = fields.get("server_url")?;
    let account = [fields.take("connector_id"), fields.take("tunnel_id")];
    let secret = [fields.take("authorization"), fields.take("headers")]
        .into_iter()
        .flatten()
        .any(|value| value != json!("") && value != json!({}));
    let allowed = fields.take("allowed_tools");
    let approval = fields.take("require_approval");
    fields.lost(
        &["tools.mcp.server_description"],
        "the target reads the description from the server",
        report,
    );
    if account.iter().any(Option::is_some) {
        left_out(
            "connectors and tunnels belong to the OpenAI account",
            report,
        );
        return Ok(None);
    }
    if secret {
        left_out(
            "the server needs a credential, which stays with the provider it was meant for",
            report,
        );
        return Ok(None);
    }
    let Some(url) = address(url, report) else {
        return Ok(None);
    };
    let allowed_tools = match allowed {
        None => None,
        Some(filter) => match tool_names(&filter) {
            Some(names) => Some(names),
            None => {
                left_out("the allowed tools depend on server annotations", report);
                return Ok(None);
            }
        },
    };
    let approval = match approval {
        Some(Value::String(mode)) if mode == "never" => Approval::Never,
        Some(Value::Object(filter)) => filter
            .get("never")
            .and_then(tool_names)
            .map_or(Approval::Always, Approval::Except),
        // The default.
        _ => Approval::Always,
    };
    let kind = ToolKind::Mcp {
        server: server.clone(),
        url: Some(url),
        allowed_tools,
        approval,
    };
    Ok(Some(tool(server, kind, Execution::Server)))
}

/// The names in a list or filter, unless it also selects by annotation.
fn tool_names(filter: &Value) -> Option<Vec<String>> {
    let list = match filter {
        Value::Object(filter) if filter.get("read_only").is_some_and(|v| !v.is_null()) => {
            return None;
        }
        Value::Object(filter) => filter.get("tool_names")?,
        list => list,
    };
    list.as_array()?
        .iter()
        .map(|name| name.as_str().map(Into::into))
        .collect()
}

pub(super) fn accepts(dialect: Dialect, server: &str) -> bool {
    !server.is_empty()
        && names::wire(dialect, &super::tools::tool_name(server.into())) == server
        && (dialect != Dialect::OpenAiResponses || server.as_bytes()[0].is_ascii_alphabetic())
}

/// The toolset still holds the server's address, which [`servers`] moves out once
/// the tool choice has settled what is declared.
pub(super) fn encode_toolset(tool: Tool, search: bool, report: &mut Report) -> Option<Value> {
    let ToolKind::Mcp {
        server,
        url: Some(url),
        mut allowed_tools,
        approval,
    } = tool.kind
    else {
        return None;
    };
    if !accepts(Dialect::Claude, &server) {
        left_out("the target does not accept the server's name", report);
        return None;
    }
    match approval {
        Approval::Never => {}
        Approval::Always => {
            left_out("the target runs tools without asking for approval", report);
            return None;
        }
        Approval::Except(free) => {
            narrow(&mut allowed_tools, &free);
            left_out("tools that need approval are not enabled", report);
        }
    }
    let mut out = Map::new();
    out.insert("type".into(), "mcp_toolset".into());
    out.insert("mcp_server_name".into(), server.into());
    out.insert("url".into(), url.into());
    let mut default = Map::new();
    if let Some(allowed) = allowed_tools {
        if allowed.is_empty() {
            return None;
        }
        default.insert("enabled".into(), false.into());
        let configs: Map<_, _> = allowed
            .into_iter()
            .map(|name| (name, json!({ "enabled": true })))
            .collect();
        out.insert("configs".into(), configs.into());
    }
    if tool.defer_loading == Some(true) {
        if search {
            default.insert("defer_loading".into(), true.into());
        } else {
            report.loss(
                "tools.defer_loading",
                "deferred tools are declared up front",
            );
        }
    }
    if !default.is_empty() {
        out.insert("default_config".into(), default.into());
    }
    put(
        &mut out,
        "cache_control",
        tool.cache_control.as_ref().map(claude_cache),
    );
    Some(out.into())
}

/// Every connected server needs exactly one toolset.
pub(super) fn servers(tools: &mut [Value]) -> Vec<Value> {
    tools
        .iter_mut()
        .filter(|tool| tool["type"] == "mcp_toolset")
        .filter_map(|tool| {
            let url = tool.as_object_mut()?.remove("url")?;
            Some(json!({ "type": "url", "name": tool["mcp_server_name"], "url": url }))
        })
        .collect()
}

pub(super) fn encode_responses(tool: Tool, search: bool, report: &mut Report) -> Option<Value> {
    let ToolKind::Mcp {
        server,
        url: Some(url),
        allowed_tools,
        approval,
    } = tool.kind
    else {
        return None;
    };
    if !accepts(Dialect::OpenAiResponses, &server) {
        left_out("the target does not accept the server's name", report);
        return None;
    }
    let approval = match approval {
        Approval::Never => json!("never"),
        Approval::Always => json!("always"),
        Approval::Except(names) => json!({ "never": { "tool_names": names } }),
    };
    let mut out = Map::new();
    out.insert("type".into(), "mcp".into());
    out.insert("server_label".into(), server.into());
    out.insert("server_url".into(), url.into());
    out.insert("require_approval".into(), approval);
    put(&mut out, "allowed_tools", allowed_tools);
    if tool.defer_loading == Some(true) {
        if search {
            out.insert("defer_loading".into(), true.into());
        } else {
            report.loss(
                "tools.defer_loading",
                "deferred tools are declared up front",
            );
        }
    }
    Some(out.into())
}

/// Whether a Messages body uses the connector, in its tools or in its history.
pub(crate) fn is_used(body: &Value) -> bool {
    let blocks = |message: &Value| {
        message["content"].as_array().is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block["type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("mcp_"))
            })
        })
    };
    body.get("mcp_servers").is_some()
        || body["messages"]
            .as_array()
            .is_some_and(|list| list.iter().any(blocks))
}
