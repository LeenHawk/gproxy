//! MCP servers, which v4 kept as providers, and who may use their tools.
use super::{
    document::{Builder, Data},
    network::Network,
    report::Report,
    source::{ApiKey, Credential, MasterKey, Provider, Source},
};
use crate::{Result, bootstrap};
use gpmux::{
    billing::policy::{Ceiling, Condition, Effect, Permission, Rule, Selector, UpstreamModel},
    config::{McpCredential, McpServer},
    mcp::{self, Nature},
    standard::Credentials,
};
use sea_orm::FromQueryResult;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const CHANNEL: &str = "mcp";

#[derive(FromQueryResult)]
struct Scope {
    id: String,
    user_id: Option<String>,
    api_key_id: Option<String>,
    scope: String,
    action: String,
    priority: i32,
}

#[derive(FromQueryResult)]
struct ToolNature {
    provider_id: String,
    tool: String,
    nature: String,
}

pub struct Servers {
    providers: Vec<Provider>,
    credentials: Vec<Credential>,
    scopes: Vec<Scope>,
    natures: Vec<ToolNature>,
}

/// Rows that name an object of an MCP server had no effect in v4.
fn drop_rows<T>(rows: &mut Vec<T>, table: &str, report: &mut Report, belongs: impl Fn(&T) -> bool) {
    rows.retain(|row| {
        let belongs = belongs(row);
        if belongs {
            report.skipped(table, "names an MCP server, ignored by v4");
        }
        !belongs
    });
}

impl Servers {
    /// Takes the servers out of `data`, so that nothing treats them as model
    /// providers.
    pub async fn take(
        source: Option<&Source>,
        data: &mut Data,
        report: &mut Report,
    ) -> Result<Self> {
        let providers: Vec<_> = data
            .providers
            .extract_if(.., |provider| provider.channel == CHANNEL)
            .collect();
        let ids: BTreeSet<_> = providers.iter().map(|p| p.id.clone()).collect();
        let credentials: Vec<_> = data
            .credentials
            .extract_if(.., |credential| ids.contains(&credential.provider_id))
            .collect();
        let owned: BTreeSet<_> = credentials.iter().map(|c| c.id.as_str()).collect();
        let names = |id: &String| ids.contains(id);
        drop_rows(&mut data.provider_models, "provider_models", report, |r| {
            names(&r.provider_id)
        });
        drop_rows(&mut data.route_members, "route_members", report, |r| {
            names(&r.provider_id)
        });
        drop_rows(&mut data.operation_rules, "operation_rules", report, |r| {
            names(&r.provider_id)
        });
        drop_rows(
            &mut data.operation_endpoints,
            "operation_endpoints",
            report,
            |r| names(&r.provider_id),
        );
        drop_rows(
            &mut data.provider_rule_sets,
            "provider_rewrite_rule_sets",
            report,
            |r| names(&r.provider_id),
        );
        drop_rows(&mut data.permissions, "permissions", report, |r| {
            r.provider_id.as_ref().is_some_and(names)
        });
        drop_rows(&mut data.price_rules, "price_rules", report, |r| {
            r.provider_id.as_ref().is_some_and(names)
        });
        drop_rows(&mut data.quotas, "quotas", report, |r| {
            names(&r.owner_id) || owned.contains(r.owner_id.as_str())
        });
        data.used_models.retain(|used| !names(&used.provider_id));
        let (scopes, natures) = match source {
            Some(source) => (
                source.all("SELECT * FROM mcp_scopes ORDER BY id").await?,
                source
                    .all("SELECT * FROM mcp_tool_natures ORDER BY id")
                    .await?,
            ),
            None => Default::default(),
        };
        Ok(Self {
            providers,
            credentials,
            scopes,
            natures,
        })
    }

    /// Returns the key policies of keys with rules of their own.
    pub async fn convert(
        mut self,
        master: &MasterKey,
        vault: &Credentials,
        network: &mut Network,
        builder: &mut Builder<'_>,
        keys: &[ApiKey],
        report: &mut Report,
    ) -> Result<BTreeMap<String, String>> {
        // v4 preferred the most personal one.
        self.credentials.sort_by_key(|c| {
            let rank = match (&c.user_id, &c.team_id, &c.organization_id) {
                (Some(_), ..) => 0,
                (_, Some(_), _) => 1,
                (.., Some(_)) => 2,
                _ => 3,
            };
            (rank, c.id.clone())
        });
        let mut servers = BTreeMap::new();
        let mut converted = BTreeSet::new();
        for provider in std::mem::take(&mut self.providers) {
            let own: Vec<_> = self
                .credentials
                .extract_if(.., |c| c.provider_id == provider.id)
                .collect();
            let server = self
                .server(master, vault, network, &provider, &own, report)
                .await?;
            let Some(mut server) = server else {
                report.skipped("providers", "v5 cannot use its address");
                for _ in &own {
                    report.skipped("credentials", "its MCP server is left out");
                }
                continue;
            };
            builder.credentials(
                own.iter()
                    .filter(|c| server.credentials.iter().any(|known| known.id == c.id)),
                report,
            );
            report.migrated("providers");
            let taken = |id: &str| servers.values().any(|known| known == id);
            let wanted = server.id.clone();
            let mut next = 2;
            while taken(&server.id) {
                let suffix = format!("-{next}");
                let kept = wanted.len().min(mcp::MAX_SERVER_ID - suffix.len());
                server.id = format!("{}{suffix}", &wanted[..kept]);
                next += 1;
            }
            if server.id != provider.name {
                report.warn(format!(
                    "MCP server {}: is now {} in its address and in tool names",
                    provider.name, server.id
                ));
            }
            report
                .providers
                .insert(server.id.clone(), provider.name.clone());
            converted.insert(provider.id.clone());
            servers.insert(provider.name.clone(), server.id.clone());
            builder.document.mcp_servers.push(server);
        }
        for row in &self.natures {
            if !converted.contains(&row.provider_id) {
                report.skipped("mcp_tool_natures", "its MCP server is left out");
            }
        }
        Ok(self.access(&servers, builder, keys, report))
    }

    async fn server(
        &self,
        master: &MasterKey,
        vault: &Credentials,
        network: &mut Network,
        provider: &Provider,
        own: &[Credential],
        report: &mut Report,
    ) -> Result<Option<McpServer>> {
        let owner = format!("MCP server {}", provider.name);
        let url = provider.base_url.clone().unwrap_or_default();
        if let Err(reason) = mcp::check_url(&url) {
            report.warn(format!("{owner}: left out: {reason}"));
            return Ok(None);
        }
        let config: Value = serde_json::from_str(&provider.config).unwrap_or_default();
        let fixed: BTreeMap<String, String> = config["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect();
        let key_header = config["auth_header"].as_str();
        let mut enabled = provider.enabled;
        let binding = match network.server(vault, provider).await? {
            Ok(binding) => binding,
            Err(reason) => {
                enabled = false;
                report.warn(format!("{owner}: disabled, {reason}"));
                None
            }
        };
        let mut credentials = Vec::new();
        for row in own {
            let id = &row.id;
            if row.proxy.is_some() || row.connection_profile_id.is_some() {
                report.warn(format!(
                    "credential {id}: its own proxy and connection profile are not carried over, \
                     it uses those of {owner}"
                ));
            }
            let secret = if row.secret.is_empty() {
                None
            } else {
                stored(
                    &url,
                    &fixed,
                    key_header,
                    row,
                    &master.unseal(id, &row.secret)?,
                )
            };
            let Some(secret) = secret else {
                report.skipped("credentials", "v5 cannot read its secret");
                report.warn(format!(
                    "credential {id}: left out, enter it again for {owner}"
                ));
                continue;
            };
            vault
                .put(id, &secret, None)
                .await
                .map_err(|error| format!("cannot store credential {id}: {error}"))?;
            report.migrated("credentials");
            credentials.push(McpCredential {
                id: id.clone(),
                label: row.label.clone().unwrap_or_default(),
            });
        }
        let mut tools = BTreeMap::new();
        for row in self.natures.iter().filter(|n| n.provider_id == provider.id) {
            match serde_json::from_value::<Nature>(json!(row.nature)) {
                Ok(nature) => {
                    tools.insert(row.tool.clone(), nature);
                    report.migrated("mcp_tool_natures");
                }
                Err(_) => report.skipped("mcp_tool_natures", "invalid, ignored by v4"),
            }
        }
        let shown = provider.display_name.as_deref().unwrap_or_default().trim();
        Ok(Some(McpServer {
            id: server_id(&provider.name),
            name: shown.to_owned(),
            enabled,
            url,
            network: binding,
            credentials,
            tools,
        }))
    }

    /// v4 let everyone use every tool. The first rule of a user or key turned
    /// that into a refusal of whatever no rule matched.
    fn access(
        &self,
        servers: &BTreeMap<String, String>,
        builder: &mut Builder<'_>,
        keys: &[ApiKey],
        report: &mut Report,
    ) -> BTreeMap<String, String> {
        let mut policies = BTreeMap::new();
        if servers.is_empty() && self.scopes.is_empty() {
            return policies;
        }
        let rules = &mut builder.document.accounting.rules;
        let first = rules
            .permissions
            .iter()
            .map(|rule| rule.then.priority)
            .max()
            .unwrap_or_default()
            + 1;
        let every: Vec<String> = Nature::ALL.map(|n| n.operation().to_owned()).into();
        let all = |users: Selector| Condition {
            users,
            operations: Some(every.clone()),
            ..Default::default()
        };
        let mut add = |id: String, when, effect, priority| {
            rules.permissions.push(Rule {
                id,
                managed_by: None,
                disabled: false,
                when,
                then: Permission { effect, priority },
            });
        };
        if !builder.exported {
            add(
                "v4-mcp".into(),
                all(Selector::default()),
                Effect::Allow,
                first,
            );
        }

        let mut ranks: Vec<i32> = self.scopes.iter().map(|row| row.priority).collect();
        ranks.sort_unstable();
        ranks.dedup();
        let mut restricted = BTreeSet::new();
        let mut narrowed: BTreeMap<&str, Vec<(i32, bool, Target)>> = BTreeMap::new();
        for row in &self.scopes {
            let effect = match row.action.as_str() {
                "allow" => Effect::Allow,
                "deny" => Effect::Deny,
                _ => {
                    report.skipped("mcp_scopes", "invalid, ignored by v4");
                    continue;
                }
            };
            let Some(target) = Target::parse(&row.scope, servers) else {
                report.skipped("mcp_scopes", "invalid, ignored by v4");
                continue;
            };
            report.migrated("mcp_scopes");
            if let Some(key) = &row.api_key_id {
                let entry = narrowed.entry(key).or_default();
                entry.push((row.priority, effect == Effect::Allow, target));
                continue;
            }
            let Some(user) = &row.user_id else { continue };
            restricted.insert(user.clone());
            let mut when = all(ids([user.clone()]));
            if let Tools::Nature(nature) = &target.tools {
                when.operations = Some(vec![nature.operation().to_owned()]);
            }
            match &target.tools {
                Tools::Named(tool) => {
                    let reached = target.reached(servers).map(|server| UpstreamModel {
                        provider: server.clone(),
                        model: tool.clone(),
                    });
                    when.upstream_models.ids = Some(reached.collect());
                }
                _ if target.server.is_some() => {
                    when.providers.ids = Some(target.reached(servers).cloned().collect());
                }
                _ => {}
            }
            let rank = ranks.binary_search(&row.priority).unwrap_or_default() as i32;
            let priority = first + 2 + rank;
            add(format!("v4-mcp-{}", row.id), when, effect, priority);
        }
        if !restricted.is_empty() {
            let when = all(ids(restricted));
            add("v4-mcp-other".into(), when, Effect::Deny, first + 1);
        }

        for (key, mut own) in narrowed {
            own.sort_by_key(|(priority, allow, _)| (std::cmp::Reverse(*priority), *allow));
            let mut when = Condition::default();
            for server in servers.values() {
                match excluded(&own, server) {
                    Some(tools) => when
                        .upstream_models
                        .exclude
                        .ids
                        .extend(tools.into_iter().map(|tool| UpstreamModel {
                            provider: server.clone(),
                            model: tool,
                        })),
                    None => {
                        when.providers.exclude.ids.push(server.clone());
                        if own
                            .iter()
                            .any(|(_, allow, target)| *allow && target.covers(server))
                        {
                            report.warn(format!(
                                "key {key}: could use some tools of MCP server {server}. A key \
                                 policy cannot express its rules, so it can use none of them"
                            ));
                        }
                    }
                }
            }
            let every = own.iter().any(|(_, allow, target)| {
                *allow && target.server.is_none() && matches!(target.tools, Tools::All)
            });
            if every && when == Condition::default() {
                continue;
            }
            report.warn(format!(
                "key {key}: its MCP rules cover the present servers, exclude new ones in its key \
                 policy"
            ));
            let manages = keys.iter().any(|row| row.id == *key && row.management);
            let id = format!("v4-mcp-{key}");
            let management = if manages {
                bootstrap::ACTIONS.to_vec()
            } else {
                Vec::new()
            };
            rules
                .ceilings
                .insert(id.clone(), Ceiling { when, management });
            policies.insert(key.to_owned(), id);
        }
        policies
    }
}

fn ids(ids: impl IntoIterator<Item = String>) -> Selector {
    Selector {
        ids: Some(ids.into_iter().collect()),
        ..Default::default()
    }
}

enum Tools {
    All,
    Named(String),
    Nature(Nature),
}

/// `mcp:<server>:<tool>`, where `*` stands for any and `@read` for a nature.
struct Target {
    /// The v5 ID. Empty for a server that does not exist.
    server: Option<String>,
    tools: Tools,
}

impl Target {
    fn parse(scope: &str, servers: &BTreeMap<String, String>) -> Option<Self> {
        let rest = scope.strip_prefix("mcp:")?;
        let (server, tool) = if rest == "*" {
            ("*", "*")
        } else {
            rest.split_once(':')?
        };
        if server.is_empty() || tool.is_empty() {
            return None;
        }
        let server = (server != "*").then(|| servers.get(server).cloned().unwrap_or_default());
        let tools = match (tool, tool.strip_prefix('@')) {
            ("*", _) => Tools::All,
            (_, Some(nature)) => Tools::Nature(serde_json::from_value(json!(nature)).ok()?),
            _ => Tools::Named(tool.to_owned()),
        };
        Some(Self { server, tools })
    }

    fn covers(&self, server: &str) -> bool {
        self.server.as_deref().is_none_or(|own| own == server)
    }

    fn reached<'a>(
        &'a self,
        servers: &'a BTreeMap<String, String>,
    ) -> impl Iterator<Item = &'a String> {
        servers.values().filter(|server| self.covers(server))
    }
}

/// The refused tools of a server that is otherwise allowed. None if the rules
/// refuse the server or cannot be put this way.
fn excluded(rules: &[(i32, bool, Target)], server: &str) -> Option<Vec<String>> {
    let mut allowed = BTreeSet::new();
    let mut refused = Vec::new();
    for (_, allow, target) in rules.iter().filter(|(.., target)| target.covers(server)) {
        match &target.tools {
            Tools::All => return allow.then_some(refused),
            Tools::Nature(_) => return None,
            Tools::Named(tool) if *allow => {
                if !refused.contains(tool) {
                    allowed.insert(tool.clone());
                }
            }
            Tools::Named(tool) => {
                if !allowed.contains(tool) {
                    refused.push(tool.clone());
                }
            }
        }
    }
    None
}

/// v4 names could hold characters that no tool name can.
fn server_id(name: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let id: String = name
        .chars()
        .map(|c| if safe(c) { c } else { '-' })
        .take(mcp::MAX_SERVER_ID)
        .collect();
    if id.is_empty() { "mcp".into() } else { id }
}

fn stored(
    url: &str,
    fixed: &BTreeMap<String, String>,
    key_header: Option<&str>,
    row: &Credential,
    secret: &Value,
) -> Option<String> {
    let mut headers = fixed.clone();
    let text = |field: &str| secret[field].as_str().map(str::to_owned);
    if let Some(access_token) = text("access_token") {
        let client = &secret["provider_secrets"];
        let token = json!({
            "access_token": access_token,
            "refresh_token": secret["refresh_token"],
            "resource": client["resource"],
            "client": client,
        });
        return match serde_json::from_value(token) {
            Ok(token) => mcp::sealed(url, headers, None, Some(token), row.expires_at_ms),
            Err(_) => mcp::sealed(url, headers, Some(access_token), None, row.expires_at_ms),
        };
    }
    let mut key = text("api_key");
    if key.is_none() && secret.as_object().is_none_or(|fields| !fields.is_empty()) {
        return None;
    }
    if let Some(name) = key_header
        && let Some(value) = key.take()
    {
        headers.insert(name.to_owned(), value);
    }
    mcp::sealed(url, headers, key, None, row.expires_at_ms)
}
