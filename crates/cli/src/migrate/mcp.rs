//! MCP servers, which v4 kept as providers, and who may use their tools.
use super::{
    document::{Builder, Data},
    network::Network,
    report::Report,
    source::{ApiKey, Credential, MasterKey, Provider, Source},
};
use crate::Result;
use gyrcora::{
    billing::policy::{Condition, Effect, Permission, Rule, Selector, UpstreamModel},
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

    pub async fn convert(
        mut self,
        master: &MasterKey,
        vault: &Credentials,
        network: &mut Network,
        builder: &mut Builder<'_>,
        keys: &[ApiKey],
        report: &mut Report,
    ) -> Result<()> {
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
        self.access(&servers, builder, keys, report);
        Ok(())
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
    ) {
        if servers.is_empty() && self.scopes.is_empty() {
            return;
        }
        let rules = &mut builder.document.accounting.rules;
        let first = rules
            .permissions
            .iter()
            .map(|rule| rule.then.priority)
            .max()
            .unwrap_or_default()
            + 1;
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
            add("v4-mcp".into(), all(), Effect::Allow, first);
        }

        let mut users: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
        let mut narrowed: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
        let mut rows = Vec::new();
        for scope in &self.scopes {
            let effect = match scope.action.as_str() {
                "allow" => Effect::Allow,
                "deny" => Effect::Deny,
                _ => {
                    report.skipped("mcp_scopes", "invalid, ignored by v4");
                    continue;
                }
            };
            let Some(target) = Target::parse(&scope.scope, servers) else {
                report.skipped("mcp_scopes", "invalid, ignored by v4");
                continue;
            };
            rows.push(Row {
                scope,
                effect,
                target,
            });
        }
        rows.sort_by_key(|row| {
            let allow = row.effect == Effect::Allow;
            (std::cmp::Reverse(row.scope.priority), allow)
        });
        for row in &rows {
            if let Some(key) = &row.scope.api_key_id {
                if !keys.iter().any(|k| k.id == *key && k.kind == "user") {
                    report.skipped("mcp_scopes", "its key is not imported");
                    continue;
                }
                narrowed.entry(key).or_default().push(row);
            } else if let Some(user) = &row.scope.user_id {
                users.entry(user).or_default().push(row);
            }
            report.migrated("mcp_scopes");
        }

        let mut blocks = Vec::new();
        for (user, own) in &users {
            let mut block: Vec<_> = own
                .iter()
                .filter_map(|row| Some((matching(&[&row.target], servers)?, row.effect)))
                .collect();
            block.push((all(), Effect::Deny));
            for (when, _) in &mut block {
                when.users = ids([user.to_string()]);
            }
            blocks.push((format!("v4-mcp-{user}"), block));
        }
        // Both the user and the key had to allow a tool.
        for (key, own) in &narrowed {
            let owner = keys.iter().find(|row| row.id == *key);
            let user = owner.and_then(|row| users.get(row.user_id.as_str()));
            let mut block = Vec::new();
            for row in own {
                match user {
                    Some(user) if row.effect == Effect::Allow => {
                        block.extend(user.iter().filter_map(|limit| {
                            let when = matching(&[&row.target, &limit.target], servers)?;
                            Some((when, limit.effect))
                        }));
                    }
                    _ => block
                        .extend(matching(&[&row.target], servers).map(|when| (when, row.effect))),
                }
            }
            block.push((all(), Effect::Deny));
            for (when, _) in &mut block {
                when.keys = Some(vec![key.to_string()]);
            }
            blocks.push((format!("v4-mcp-key-{key}"), block));
        }
        // Every block refuses at its end, so the ones of keys come first.
        let mut priority = first
            + blocks
                .iter()
                .map(|(_, block)| block.len() as i32)
                .sum::<i32>();
        for (id, block) in blocks.into_iter().rev() {
            for (index, (when, effect)) in block.into_iter().enumerate() {
                add(format!("{id}-{}", index + 1), when, effect, priority);
                priority -= 1;
            }
        }
    }
}

/// What all of these cover. None if they have nothing in common.
fn matching(targets: &[&Target], servers: &BTreeMap<String, String>) -> Option<Condition> {
    let mut when = all();
    let mut tool = None;
    let mut nature = None;
    for target in targets {
        match &target.tools {
            Tools::All => {}
            Tools::Named(name) if tool.is_none_or(|other| other == name) => tool = Some(name),
            Tools::Nature(own) if nature.is_none_or(|other| other == own) => nature = Some(own),
            _ => return None,
        }
    }
    let reached: Vec<String> = servers
        .values()
        .filter(|server| targets.iter().all(|target| target.covers(server)))
        .cloned()
        .collect();
    if let Some(nature) = nature {
        when.operations = Some(vec![nature.operation().to_owned()]);
    }
    if let Some(tool) = tool {
        let tools = reached.into_iter().map(|provider| UpstreamModel {
            provider,
            model: tool.clone(),
        });
        when.upstream_models.ids = Some(tools.collect());
    } else if targets.iter().any(|target| target.server.is_some()) {
        when.providers.ids = Some(reached);
    }
    Some(when)
}

/// Every tool of every server.
fn all() -> Condition {
    Condition {
        operations: Some(Nature::ALL.map(|n| n.operation().to_owned()).into()),
        ..Default::default()
    }
}

/// An access rule of v4 that is valid.
struct Row<'a> {
    scope: &'a Scope,
    effect: Effect,
    target: Target,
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
