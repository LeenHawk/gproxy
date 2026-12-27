use super::{Document, Result};
use crate::{management::ManagementError, observability::is_secret_parameter};
use gyrcora_mcp::{Nature, tool::valid_server_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Access rules treat a server as a provider of the channel `mcp` and its
/// tools as upstream models.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct McpServer {
    /// Part of tool names and of the endpoint's path. Unique among providers.
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "super::document::enabled")]
    pub enabled: bool,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub network: Option<super::NetworkBinding>,
    /// A caller uses the first one that is visible to them.
    #[serde(default)]
    pub credentials: Vec<McpCredential>,
    /// What tools do, where the server's own statement is not to be believed.
    #[serde(default)]
    pub tools: BTreeMap<String, Nature>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct McpCredential {
    pub id: String,
    #[serde(default)]
    pub label: String,
}

fn invalid(field: String, reason: &str) -> ManagementError {
    ManagementError::InvalidField {
        field,
        reason: reason.into(),
    }
}

/// The parsed address of a server. Its query is not encrypted.
pub(crate) fn server_url(raw: &str) -> std::result::Result<url::Url, &'static str> {
    let url = url::Url::parse(raw).map_err(|_| "expected an HTTPS address")?;
    let mut bare = url.clone();
    bare.set_query(None);
    crate::standard::trusted(bare.as_str())
        .map_err(|_| "expected HTTPS or loopback HTTP without credentials or a fragment")?;
    if url
        .query_pairs()
        .any(|(name, _)| is_secret_parameter(&name))
    {
        return Err("a secret belongs in a credential, not in the address");
    }
    Ok(url)
}

impl Document {
    pub(super) fn check_mcp(&self) -> Result<()> {
        for (i, server) in self.mcp_servers.iter().enumerate() {
            if !valid_server_id(&server.id) {
                return Err(invalid(
                    format!("mcp_servers.{i}.id"),
                    "expected 1 to 32 letters, digits, '_' or '-'",
                ));
            }
            server_url(&server.url)
                .map_err(|reason| invalid(format!("mcp_servers.{i}.url"), reason))?;
        }
        Ok(())
    }

    pub(crate) fn mcp_credentials(&self) -> impl Iterator<Item = &str> {
        let servers = self.mcp_servers.iter();
        servers.flat_map(|server| server.credentials.iter().map(|c| c.id.as_str()))
    }

    /// The credentials of all providers and MCP servers.
    pub(crate) fn credentials(&self) -> impl Iterator<Item = &str> {
        let providers = self.providers.iter().flat_map(|p| &p.credentials);
        providers
            .map(|c| c.id.as_str())
            .chain(self.mcp_credentials())
    }
}
