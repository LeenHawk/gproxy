//! First start: the initial document, the administrator, the upstream keys and
//! one gateway key. Nothing here runs once a configuration is published.
use crate::{Result, config::Config, context, secrets};
use gpmux::{
    billing::{
        policy::{
            Condition, Effect, ManagementAction as Action, ManagementCondition, Permission,
            Resources, Rule, Selector,
        },
        pricing::{Edition, Plan},
    },
    config::{Document, Provider},
    engine::routing::Credential,
    standard::Credentials,
    store::{
        Store,
        identity::{Account, KeyQuery, KeySettings},
    },
};
use std::{env, fs, io::Write, path::Path, time::UNIX_EPOCH};

pub const ADMIN: &str = "admin";

pub fn now_ms() -> i64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64
}

pub const ACTIONS: [Action; 20] = [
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
    Action::ManageStrategies,
    Action::ManageRewrites,
    Action::ManageProviders,
    Action::ManageCredentials,
    Action::ViewUsage,
    Action::ViewBilling,
    Action::ViewCosts,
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
/// personal API keys and view their own usage.
pub fn document(config: &Config) -> Document {
    let providers = config
        .providers
        .iter()
        .map(|p| Provider {
            id: p.id.clone(),
            name: p.id.clone(),
            enabled: true,
            channel: p.channel.clone(),
            pool: "default".into(),
            weight: None,
            credential_strategy: None,
            forward_thinking: true,
            sync_models: false,
            credentials: vec![Credential {
                id: p.id.clone(),
                label: None,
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
            actions: vec![Action::ManageKeys, Action::ViewUsage],
            resources: Resources::Own,
            ids: None,
        },
        allow,
    ));
    rules.sell = vec![rule("free-sell", Condition::default(), "free".to_owned())];
    rules.cost = vec![rule("free-cost", Condition::default(), "free".to_owned())];
    document.accounting.plans = vec![Edition {
        id: "free".into(),
        version: 1,
        from_ms: 0,
        until_ms: None,
        terms: Plan::Free,
    }];
    // Metadata only. Bodies are opt-in through management.
    document.capture.downstream.metadata = true;
    document.capture.upstream.metadata = true;
    document.retention.records_secs = Some(30 * 86400);
    document.retention.bodies_secs = Some(7 * 86400);
    document.retention.max_body_bytes = Some(1 << 30);
    document.execution.upload_base_url = config.public_url.clone();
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
            let material = gpmux::channel::builtin::Material::import(
                &provider.channel,
                &secret,
                config.public_url.as_deref(),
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

pub async fn administrator(store: &Store, data_dir: &Path) -> Result<()> {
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
    // Secure the destination before issuing a secret that cannot be read again.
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
    let issued = store.create_key(&account, settings, now_ms()).await;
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
