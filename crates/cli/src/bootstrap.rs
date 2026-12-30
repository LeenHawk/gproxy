//! First start: the initial document, the administrator, the upstream keys and
//! one gateway key. Nothing here runs once a configuration is published.
use crate::{Result, config::Config, context, secrets};
use gproxy::{
    billing::{
        policy::{
            Condition, Effect, ManagementAction as Action, ManagementCondition, Permission,
            Resources, Rule, Selector,
        },
        pricing::Tariff,
    },
    config::{Document, Provider},
    engine::routing::Credential,
    standard::{Credentials, seal_key},
    store::{
        Store,
        identity::{Account, KeyPrefix, KeyQuery, KeySettings},
    },
};
use std::{env, fs, io::Write, path::Path, time::UNIX_EPOCH};

pub const ADMIN: &str = "admin";

pub fn now_ms() -> i64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64
}

pub const ACTIONS: [Action; 18] = [
    Action::ViewConfiguration,
    Action::ManageConfiguration,
    Action::ManageKeys,
    Action::ManageMembers,
    Action::ManageUsers,
    Action::ManageOrganizations,
    Action::ManageGroups,
    Action::ManageGroupMembers,
    Action::ManagePermissions,
    Action::ManagePrices,
    Action::ManageLimits,
    Action::ManageRewrites,
    Action::ManageProviders,
    Action::ManageCredentials,
    Action::ViewUsage,
    Action::ViewBilling,
    Action::ViewLogs,
    Action::ViewLogBodies,
];

fn rule<T, W>(id: &str, when: W, then: T) -> Rule<T, W> {
    Rule {
        id: id.into(),
        managed_by: None,
        disabled: false,
        when,
        then,
    }
}

/// Only the initial administrator manages the platform. Users may issue
/// personal API keys, add their own upstream credentials and view their usage.
pub fn document(config: &Config) -> Document {
    let providers = config
        .providers
        .iter()
        .map(|p| Provider {
            id: p.id.clone(),
            name: p.id.clone(),
            enabled: true,
            channel: p.channel.clone(),
            weight: None,
            credential_strategy: None,
            forward_thinking: true,
            sync_models: false,
            credentials: vec![Credential {
                id: p.id.clone(),
                label: None,
                owner: None,
                weight: None,
                slots: None,
                network: None,
            }],
            models: p.models.clone(),
            model_routes: Default::default(),
            operation_routes: Default::default(),
            network: None,
            timeouts: None,
            profile: Some(p.id.clone()),
        })
        .collect();
    let mut document = Document {
        providers,
        ..Default::default()
    };
    let admin = || Selector {
        ids: Some(vec![ADMIN.to_owned()]),
        ..Default::default()
    };
    let allow = Permission {
        effect: Effect::Allow,
        priority: 0,
    };
    let rules = &mut document.accounting.rules;
    rules.permissions = vec![rule("gateway-access", Condition::default(), allow)];
    rules.management = vec![rule(
        "admin-management",
        ManagementCondition {
            scope: Default::default(),
            users: admin(),
            actions: ACTIONS.to_vec(),
            resources: Resources::All,
            ids: None,
        },
        allow,
    )];
    rules.management.push(rule(
        "personal-access",
        ManagementCondition {
            scope: Default::default(),
            users: Default::default(),
            actions: vec![
                Action::ManageKeys,
                Action::ManageCredentials,
                Action::ViewUsage,
            ],
            resources: Resources::Own,
            ids: None,
        },
        allow,
    ));
    rules.prices = vec![rule("free", Condition::default(), Tariff::Free)];
    // Metadata only. Bodies are opt-in through management.
    document.capture.downstream.metadata = true;
    document.capture.upstream.metadata = true;
    document.retention.records_secs = Some(30 * 86400);
    document.retention.bodies_secs = Some(7 * 86400);
    document.retention.max_body_bytes = Some(1 << 30);
    document.clients.cors_origins = config.cors_origins.clone();
    document.clients.trusted_proxies = config.trusted_proxies.clone();
    document.execution.upload_base_url = config.public_base_url.clone();
    document
}

/// Import the keys that an interrupted first start has not stored yet.
pub async fn credentials(config: &Config, store: &Store, vault: &Credentials) -> Result<()> {
    let profiles = config.profiles();
    let ids: Vec<&str> = config.providers.iter().map(|p| p.id.as_str()).collect();
    let stored = store
        .credential_versions(&ids)
        .await
        .map_err(context("list credentials"))?;
    for provider in &config.providers {
        let id = &provider.id;
        if stored.contains_key(id) {
            continue;
        }
        let name = &provider.api_key_env;
        let secret = env::var(name)
            .ok()
            .filter(|secret| !secret.is_empty())
            .ok_or_else(|| format!("set {name} to import the key of provider {id}"))?;
        let secret = if profiles[id].uses_vendor() {
            let material = gproxy::channel::builtin::Material::import(
                &provider.channel,
                &secret,
                config.public_base_url.as_deref(),
                None,
            )
            .map_err(context("import vendor credential"))?;
            serde_json::to_string(&material)?
        } else {
            secret
        };
        vault
            .put(id, &secret, None)
            .await
            .map_err(context("store credential"))?;
    }
    Ok(())
}

/// The password applies at every start, so it also recovers a lost one.
pub async fn password(config: &Config, store: &Store) -> Result<()> {
    let Some(password) = &config.admin.password else {
        return Ok(());
    };
    if password.chars().count() < 8 {
        tracing::warn!("the administrator password has fewer than 8 characters");
    }
    let name = config.admin.user.as_deref().unwrap_or(ADMIN);
    gproxy_axum::operator::set_password(store, ADMIN, name, password)
        .await
        .map_err(context("set the administrator password"))
}

/// `key` is used instead of a generated one.
pub async fn administrator(
    store: &Store,
    vault: &Credentials,
    data_dir: &Path,
    key: Option<&str>,
) -> Result<()> {
    // Keep a later decision to disable this user.
    if store
        .user_enabled(ADMIN)
        .await
        .map_err(context("read administrator"))?
        .is_none()
    {
        store
            .set_user_enabled(ADMIN, true)
            .await
            .map_err(context("create administrator"))?;
    }
    // Revoked keys are listed too, so a revoked bootstrap key stays revoked.
    let existing = store
        .keys(KeyQuery {
            user_id: Some(ADMIN),
            limit: 1,
            ..Default::default()
        })
        .await
        .map_err(context("list keys"))?;
    if !existing.is_empty() {
        return Ok(());
    }
    // Secure the destination before issuing a secret.
    let path = data_dir.join("api.key");
    let mut file = secrets::create(&path).map_err(|e| {
        format!(
            "cannot create {} (move an old one away): {e}",
            path.display()
        )
    })?;
    let account = Account {
        user_id: ADMIN.into(),
        organization_id: None,
    };
    let settings = KeySettings {
        name: "bootstrap".into(),
        ..Default::default()
    };
    let seal = |id: &str, secret: &str| seal_key(vault, id, secret);
    let issued = match key {
        Some(key) => {
            store
                .adopt_key(&account, key.to_owned(), settings, now_ms(), &seal)
                .await
        }
        None => {
            store
                .create_key(&account, KeyPrefix::Sk, settings, now_ms(), &seal)
                .await
        }
    };
    let (_, secret) = match issued {
        Ok(issued) => issued,
        Err(error) => {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(context("create gateway key")(error));
        }
    };
    writeln!(file, "{secret}")
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(())
}
