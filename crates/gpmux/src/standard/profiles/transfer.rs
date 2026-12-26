//! The configuration of an instance as one file, and back. The document only
//! refers to connections, proxies and credentials, so they travel beside it.
use super::*;
use crate::{
    billing::pricing::Named,
    config::{ClientProxy, Manager, proxy_address},
    observability::{is_secret_field, is_secret_parameter},
    rewrite::{Action, Edit, Rule as Rewrite, Target},
    store::Facts,
};
use std::collections::BTreeMap;

const FORMAT: &str = "gpmux-configuration";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: String,
    version: u32,
    exported_at_ms: i64,
    /// Whether the file holds credentials, passwords and secret settings.
    secrets: bool,
    document: Document,
    /// By the name that providers refer to.
    connections: BTreeMap<String, Profile>,
    #[serde(default)]
    model_facts: BTreeMap<String, BTreeMap<String, Facts>>,
    /// Proxy URLs by client profile.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    proxies: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    credentials: BTreeMap<String, String>,
    /// Paths of the secrets that were left out.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    omitted: BTreeSet<String>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ImportConfiguration {
    /// The text of the exported file.
    pub file: String,
    /// Remove everything that the file does not contain. Otherwise it is kept,
    /// and only entries with the same ID are overwritten.
    pub replace: bool,
}

/// What an import changes besides the document.
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ImportChanges {
    pub credentials_added: Vec<String>,
    pub credentials_changed: Vec<String>,
    pub credentials_removed: Vec<String>,
    /// Neither in the file nor stored here.
    pub credentials_missing: Vec<String>,
    /// Providers that are disabled because a credential is missing.
    pub providers_disabled: Vec<String>,
    /// Paths of secrets that are neither in the file nor stored here.
    pub incomplete: Vec<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ImportPreview {
    pub revision: i64,
    /// Whether the file holds secrets.
    pub secrets: bool,
    /// The configuration after the import.
    pub document: Document,
    pub changes: ImportChanges,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ImportResult {
    pub revision: i64,
    pub changes: ImportChanges,
    /// Changed at the same time by someone else, and therefore left alone.
    pub credentials_failed: Vec<String>,
}

struct Plan {
    revision: i64,
    secrets: bool,
    document: Document,
    changes: ImportChanges,
    /// By provider ID.
    connections: BTreeMap<String, Profile>,
    proxies: BTreeMap<String, String>,
    credentials: BTreeMap<String, String>,
    model_facts: BTreeMap<String, Vec<(String, Facts)>>,
}

impl Bound {
    fn profile(&self) -> Profile {
        let mut credential_ids: Vec<_> = self.credential_ids.iter().cloned().collect();
        credential_ids.sort();
        Profile {
            channel: self.channel.clone(),
            channel_config: self.vendor.as_ref().and_then(|v| v.as_object().cloned()),
            base_url: self.base.clone(),
            endpoints: self.endpoint_urls.clone(),
            openai_api: self.openai_api,
            websocket: self.websocket,
            token_url: self.token_url.clone(),
            generic: self.channel == "openai" && self.vendor.is_none(),
            setup_network: self.setup_network.clone(),
            credential_ids,
            services: self.services,
        }
    }
}

fn same(left: &Profile, right: &Profile) -> bool {
    let value = |profile| serde_json::to_value(profile).ok();
    value(left) == value(right)
}

fn referenced(document: &Document) -> BTreeSet<String> {
    let providers = document.providers.iter().flat_map(|p| &p.credentials);
    providers
        .map(|credential| credential.id.as_str())
        .chain(document.mcp_credentials())
        .map(str::to_owned)
        .collect()
}

/// The text of an edit that writes a header, parameter or field with a secret name.
fn secret_edit(rule: &mut Rewrite) -> Option<(String, &mut Action)> {
    let (Rewrite::Request {
        name,
        request: edit,
    }
    | Rewrite::Response {
        name,
        response: edit,
    }) = rule;
    let Edit {
        targets, action, ..
    } = edit;
    let secret = targets.iter().any(|target| match target {
        Target::Header(target) | Target::Query(target) => is_secret_parameter(target),
        Target::Json { path, .. } => is_secret_field(path),
        Target::Body => match &*action {
            Action::JsonPatch(steps) => steps
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|step| step["path"].as_str())
                .any(is_secret_field),
            _ => false,
        },
    });
    let writes = matches!(
        action,
        Action::Set(_)
            | Action::Replace { .. }
            | Action::ReplaceMatch { .. }
            | Action::Insert(_)
            | Action::Merge(_)
            | Action::JsonPatch(_)
    );
    (secret && writes).then(|| (format!("rewrites.{name}"), action))
}

fn blank(action: &mut Action) {
    match action {
        Action::Merge(value) if value.is_object() => *value = serde_json::json!({}),
        Action::Set(value) | Action::Insert(value) | Action::Merge(value) => *value = "".into(),
        Action::JsonPatch(steps) => *steps = serde_json::json!([]),
        Action::Replace { from, to } => (*from, *to) = ("".into(), "".into()),
        Action::ReplaceMatch { with, .. } => with.clear(),
        _ => {}
    }
}

/// Entries of the file replace those with the same ID in place. New ones follow.
fn merge<T: Clone>(next: &mut Vec<T>, current: &[T], id: impl Fn(&T) -> String) {
    let mut result = current.to_vec();
    for entry in next.drain(..) {
        match result.iter_mut().find(|old| id(old) == id(&entry)) {
            Some(old) => *old = entry,
            None => result.push(entry),
        }
    }
    *next = result;
}

macro_rules! merge_maps {
    ($next:expr, $current:expr; $($($field:ident).+),* $(,)?) => {
        $(for (key, value) in &$current.$($field).+ {
            if !$next.$($field).+.contains_key(key) {
                $next.$($field).+.insert(key.clone(), value.clone());
            }
        })*
    };
}

macro_rules! merge_lists {
    ($next:expr, $current:expr; $($($field:ident).+),* $(,)?) => {
        $(merge(&mut $next.$($field).+, &$current.$($field).+, |entry| entry.id.clone());)*
    };
}

/// Settings without an ID come from the file.
fn keep(next: &mut Document, current: &Document) {
    merge_maps!(next, current;
        network.profiles, clients.oauth_clients.users, offers,
        provider_rule_sets, tokenizers.models, accounting.constraints,
        accounting.credentials, accounting.rules.ceilings,
        accounting.rules.visibility.public_models,
        accounting.rules.visibility.providers,
        accounting.rules.visibility.credentials,
    );
    merge_lists!(next, current;
        providers, mcp_servers, rule_sets, accounting.rules.groups.users,
        accounting.rules.groups.providers, accounting.rules.groups.public_models,
        accounting.rules.groups.upstream_models, accounting.rules.delegations,
        accounting.rules.permissions, accounting.rules.management,
        accounting.rules.rewrites,
        accounting.rules.prices, accounting.rules.limits,
    );
    merge(
        &mut next.accounting.books,
        &current.accounting.books,
        |Named { id, .. }| id.clone(),
    );
    merge(&mut next.rewrites, &current.rewrites, |rule| match rule {
        Rewrite::Request { name, .. } | Rewrite::Response { name, .. } => name.clone(),
    });
}

fn read(text: &str) -> Result<File> {
    let refuse = |reason: String| Error::InvalidField {
        field: "file".into(),
        reason,
    };
    // Parser messages can quote a secret.
    let value: Value = serde_json::from_str(text).map_err(|error| {
        refuse(format!(
            "not a JSON file (line {}, column {})",
            error.line(),
            error.column()
        ))
    })?;
    if value.get("formatVersion").is_some() {
        return Err(refuse(
            "this is an export of version 4, use gpmux migrate".into(),
        ));
    }
    if value["format"] != FORMAT {
        return Err(refuse("not a configuration export of gpmux".into()));
    }
    if value["version"] != VERSION {
        return Err(refuse("exported by a version with another format".into()));
    }
    serde_json::from_str(text).map_err(|error| {
        refuse(format!(
            "unknown or malformed field (line {}, column {})",
            error.line(),
            error.column()
        ))
    })
}

impl Channels {
    /// The text of an export. Without `secrets` it holds none of them, and says
    /// where they are missing.
    pub async fn export(&self, manager: &Manager, secrets: bool) -> Result<String> {
        self.load_profiles().await?;
        let snapshot = manager.snapshot();
        let mut file = File {
            format: FORMAT.into(),
            version: VERSION,
            exported_at_ms: super::super::now_ms() as i64,
            secrets,
            document: snapshot.document.clone(),
            connections: BTreeMap::new(),
            model_facts: BTreeMap::new(),
            proxies: BTreeMap::new(),
            credentials: BTreeMap::new(),
            omitted: BTreeSet::new(),
        };
        for provider in &file.document.providers {
            let Some(name) = &provider.profile else {
                continue;
            };
            let mut connection = self.profile(name).await?.profile();
            if !secrets && let Some(settings) = &mut connection.channel_config {
                settings.retain(|key, value| {
                    let keep = !sensitive(key, value);
                    if !keep {
                        let path = format!("connections.{name}.{key}");
                        file.omitted.insert(path);
                    }
                    keep
                });
            }
            file.connections.insert(name.clone(), connection);
        }
        for (name, profile) in &mut file.document.network.profiles {
            let Some(ClientProxy::Explicit(reference)) = &mut profile.proxy else {
                continue;
            };
            let url = self.credentials.proxy_url(reference).await?;
            reference.revision = 0;
            if secrets {
                file.proxies.insert(name.clone(), url);
            } else if url.trim_end_matches('/') != reference.address {
                file.omitted
                    .insert(format!("network.profiles.{name}.proxy"));
            }
        }
        if !secrets {
            for (path, action) in file.document.rewrites.iter_mut().filter_map(secret_edit) {
                blank(action);
                file.omitted.insert(path);
            }
        }
        for id in referenced(&file.document) {
            if secrets {
                if let Some(text) = self.secret(&id).await? {
                    file.credentials.insert(id, text);
                }
            } else {
                file.omitted.insert(format!("credentials.{id}"));
            }
        }
        for row in self.own_facts(&file.document).await? {
            let models = file.model_facts.entry(row.provider).or_default();
            models.insert(row.model, row.own);
        }
        serde_json::to_string_pretty(&file).map_err(|_| Error::Unavailable)
    }

    async fn own_facts(&self, document: &Document) -> Result<Vec<crate::store::ModelFacts>> {
        let ids: Vec<_> = document.providers.iter().map(|p| p.id.as_str()).collect();
        let mut rows = self.credentials.store().model_facts(&ids).await?;
        rows.retain(|row| !row.own.is_empty());
        Ok(rows)
    }

    async fn secret(&self, id: &str) -> Result<Option<String>> {
        match self.credentials.text(id).await {
            Ok((text, _)) => Ok(Some(text)),
            Err(CredentialError::NotFound) => Ok(None),
            Err(_) => Err(Error::Unavailable),
        }
    }

    async fn plan(&self, manager: &Manager, input: &ImportConfiguration) -> Result<Plan> {
        let mut file = read(&input.file)?;
        self.load_profiles().await?;
        let snapshot = manager.snapshot();
        let current = &snapshot.document;
        let mut changes = ImportChanges::default();

        for (name, profile) in &mut file.document.network.profiles {
            let Some(ClientProxy::Explicit(reference)) = &mut profile.proxy else {
                file.proxies.remove(name);
                continue;
            };
            let here = current.network.profiles.get(name);
            let here = match here.and_then(|profile| profile.proxy.as_ref()) {
                Some(ClientProxy::Explicit(here)) if here.address == reference.address => {
                    Some(here)
                }
                _ => None,
            };
            let url = file.proxies.get(name);
            if let Some(url) = url {
                proxy_address(url)?;
            }
            if let Some(here) = here {
                let stored = self.credentials.proxy_url(here).await?;
                if url.is_none_or(|url| *url == stored) {
                    *reference = here.clone();
                    file.proxies.remove(name);
                }
                continue;
            }
            if url.is_none() {
                let path = format!("network.profiles.{name}.proxy");
                if file.omitted.contains(&path) {
                    changes.incomplete.push(path);
                }
                file.proxies.insert(name.clone(), reference.address.clone());
            }
        }

        for rule in &mut file.document.rewrites {
            let Some((path, action)) = secret_edit(rule) else {
                continue;
            };
            if !file.omitted.contains(&path) {
                continue;
            }
            let mut rules = current.rewrites.clone();
            let here = rules.iter_mut().filter_map(secret_edit);
            match here.into_iter().find(|(other, _)| *other == path) {
                Some((_, here)) => *action = here.clone(),
                None => changes.incomplete.push(path),
            }
        }

        let mut connections = BTreeMap::new();
        for provider in &mut file.document.providers {
            let Some(name) = provider.profile.clone() else {
                continue;
            };
            let mut connection = file
                .connections
                .remove(&name)
                .ok_or_else(|| invalid("file", &format!("the connection {name} is missing")))?;
            let here = current.providers.iter().find(|p| p.id == provider.id);
            let here = here.and_then(|provider| provider.profile.as_deref());
            let here = here.and_then(|name| Some((name, self.profiles.get(name)?)));
            let here = here.filter(|(_, bound)| bound.channel == connection.channel);
            let prefix = format!("connections.{name}.");
            for path in &file.omitted {
                let Some(key) = path.strip_prefix(&prefix) else {
                    continue;
                };
                let stored = here.as_ref().and_then(|(_, bound)| bound.vendor.as_ref());
                match stored.and_then(|settings| settings.get(key)) {
                    Some(value) => {
                        let settings = connection.channel_config.get_or_insert_default();
                        settings.insert(key.to_owned(), value.clone());
                    }
                    None => {
                        let path = format!("providers.{}.{key}", provider.id);
                        changes.incomplete.push(path);
                    }
                }
            }
            match here {
                Some((name, bound)) if same(&bound.profile(), &connection) => {
                    provider.profile = Some(name.to_owned());
                }
                _ => {
                    connections.insert(provider.id.clone(), connection);
                }
            }
        }

        let used = referenced(&file.document);
        file.credentials.retain(|id, _| used.contains(id));
        let stored = self.credentials.store().all_credential_versions().await?;
        let mut credentials = BTreeMap::new();
        for id in &used {
            let present = stored.contains_key(id);
            match file.credentials.remove(id) {
                None if !present => changes.credentials_missing.push(id.clone()),
                None => {}
                Some(text) if !present => {
                    changes.credentials_added.push(id.clone());
                    credentials.insert(id.clone(), text);
                }
                Some(text) => {
                    if self.secret(id).await?.as_ref() != Some(&text) {
                        changes.credentials_changed.push(id.clone());
                        credentials.insert(id.clone(), text);
                    }
                }
            }
        }
        let missing = |id: &String| changes.credentials_missing.contains(id);
        for provider in &mut file.document.providers {
            if provider.enabled && provider.credentials.iter().any(|c| missing(&c.id)) {
                provider.enabled = false;
                changes.providers_disabled.push(provider.id.clone());
            }
        }
        for server in &mut file.document.mcp_servers {
            server.credentials.retain(|c| !missing(&c.id));
        }

        let mut model_facts: BTreeMap<String, Vec<(String, Facts)>> = BTreeMap::new();
        if input.replace {
            for row in self.own_facts(current).await? {
                let kept = file.model_facts.get(&row.provider);
                if kept.is_none_or(|models| !models.contains_key(&row.model)) {
                    let models = model_facts.entry(row.provider).or_default();
                    models.push((row.model, Facts::new()));
                }
            }
        }
        for (provider, models) in file.model_facts {
            model_facts.entry(provider).or_default().extend(models);
        }

        let mut document = file.document;
        if input.replace {
            let used = referenced(&document);
            let unused = stored.into_keys().filter(|id| !used.contains(id));
            changes.credentials_removed = unused.collect();
        } else {
            keep(&mut document, current);
        }
        document.normalize_clients()?;
        document.compile(snapshot.revision, None)?;
        Ok(Plan {
            revision: snapshot.revision,
            secrets: file.secrets,
            document,
            changes,
            connections,
            proxies: file.proxies,
            credentials,
            model_facts,
        })
    }

    pub async fn preview_import(
        &self,
        manager: &Manager,
        input: &ImportConfiguration,
    ) -> Result<ImportPreview> {
        let plan = self.plan(manager, input).await?;
        Ok(ImportPreview {
            revision: plan.revision,
            secrets: plan.secrets,
            document: plan.document,
            changes: plan.changes,
        })
    }

    /// Nothing is in effect until the document is published. Only then are
    /// credentials that are in use replaced or deleted.
    pub async fn import(
        &self,
        manager: &Manager,
        input: &ImportConfiguration,
        expected: i64,
    ) -> Result<ImportResult> {
        let mut plan = self.plan(manager, input).await?;
        if plan.revision != expected {
            return Err(crate::config::conflict());
        }
        for (name, url) in &plan.proxies {
            let saved = self.credentials.save_proxy(url).await?;
            let profile = plan.document.network.profiles.get_mut(name);
            let profile = profile.ok_or(Error::Unavailable)?;
            profile.proxy = Some(ClientProxy::Explicit(saved));
        }
        for (provider_id, profile) in std::mem::take(&mut plan.connections) {
            let _guard = self.profiles.update.lock().await;
            self.sync_profiles().await?;
            let revision = self.profiles.current.load().revision + 1;
            let name = format!("managed-{}-{revision}", profile.channel);
            let provider = plan.document.providers.iter_mut();
            let provider = provider.into_iter().find(|p| p.id == provider_id);
            provider.ok_or(Error::Unavailable)?.profile = Some(name.clone());
            self.persist(Saved {
                name,
                provider_id: Some(provider_id),
                profile,
            })
            .await?;
        }
        let mut added = Vec::new();
        let mut published = Ok(());
        for id in &plan.changes.credentials_added {
            if let Err(error) = self.credentials.put(id, &plan.credentials[id], None).await {
                published = Err(match error {
                    CredentialError::Invalid => {
                        invalid(&format!("credentials.{id}"), "malformed credential")
                    }
                    CredentialError::Conflict => crate::config::conflict(),
                    _ => Error::Unavailable,
                });
                break;
            }
            added.push(id);
        }
        let published = match published {
            Ok(()) => manager.publish(expected, plan.document).await,
            Err(error) => Err(error),
        };
        let revision = match published {
            Ok(revision) => revision,
            Err(error) => {
                for id in added {
                    self.credentials.store().delete_credential(id).await?;
                }
                return Err(error);
            }
        };
        let mut credentials_failed = Vec::new();
        for id in &plan.changes.credentials_changed {
            let text = &plan.credentials[id];
            let saved = async {
                let _guard = self.credentials.exclusive(id).await;
                let (_, version) = self.credentials.text(id).await?;
                self.credentials.put(id, text, Some(version)).await
            };
            if saved.await.is_err() {
                credentials_failed.push(id.clone());
            }
        }
        let store = self.credentials.store();
        for id in &plan.changes.credentials_removed {
            store.delete_credential(id).await?;
        }
        for (provider, models) in &plan.model_facts {
            store.set_model_facts(provider, models).await?;
        }
        Ok(ImportResult {
            revision,
            changes: plan.changes,
            credentials_failed,
        })
    }
}
