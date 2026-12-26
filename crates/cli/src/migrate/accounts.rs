//! Users, organizations and gateway keys.
use super::{
    report::Report,
    source::{
        ApiKey, MasterKey, Member, OAuthClient, Organization, Source, Team, User, execute, hex,
    },
};
use crate::{Result, bootstrap::ADMIN, context};
use gpmux::{
    oauth::Client,
    store::{
        Store,
        identity::{Operator, Role},
    },
};
use gpmux_axum::oauth::{GRANTS, INFERENCE, MCP, MODELS_READ, check};
use sea_orm::{DatabaseConnection, Statement};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// An expiry in the past stops a key and can be lifted again.
const SUSPENDED: i64 = 1;
/// The key policy of the v4 keys that gave access to management.
pub const MANAGEMENT: &str = "v4-management";

/// Empty for a configuration export.
#[derive(Default)]
pub struct Accounts {
    pub users: Vec<User>,
    pub organizations: Vec<Organization>,
    pub teams: Vec<Team>,
    pub keys: Vec<ApiKey>,
    members: Vec<Member>,
    team_members: Vec<Member>,
    clients: Vec<OAuthClient>,
}

impl Accounts {
    pub async fn read(source: &Source) -> Result<Self> {
        let accounts = Self {
            users: source.all("SELECT * FROM users ORDER BY id").await?,
            organizations: source
                .all("SELECT * FROM organizations ORDER BY id")
                .await?,
            teams: source.all("SELECT * FROM teams ORDER BY id").await?,
            keys: source.all("SELECT * FROM api_keys ORDER BY id").await?,
            members: source
                .all("SELECT organization_id AS owner_id, user_id, role FROM organization_members")
                .await?,
            team_members: source
                .all("SELECT team_id AS owner_id, user_id, role FROM team_members")
                .await?,
            clients: source
                .all("SELECT * FROM oauth_clients ORDER BY id")
                .await?,
        };
        if accounts
            .users
            .iter()
            .any(|u| u.id == ADMIN && u.role != "admin")
        {
            return Err(
                "the v4 user with the ID \"admin\" is not an administrator, but v5 \
                 gives that ID full access"
                    .into(),
            );
        }
        Ok(accounts)
    }

    fn team(&self, id: &str) -> Option<&Team> {
        self.teams.iter().find(|team| team.id == id)
    }

    /// The organizations and teams of a user. A team brings its organization.
    pub fn memberships(&self, user: &str) -> (BTreeSet<&str>, BTreeSet<&str>) {
        let of = |row: &&Member| row.user_id == user;
        let teams: BTreeSet<&str> = self
            .team_members
            .iter()
            .filter(of)
            .map(|row| row.owner_id.as_str())
            .collect();
        let parents = teams.iter().filter_map(|id| self.team(id));
        let organizations = self
            .members
            .iter()
            .filter(of)
            .map(|row| row.owner_id.as_str())
            .chain(parents.map(|team| team.organization_id.as_str()))
            .collect();
        (organizations, teams)
    }

    pub fn administrators(&self) -> Vec<String> {
        let rows = self.users.iter().filter(|user| user.role == "admin");
        rows.map(|user| user.id.clone()).collect()
    }

    /// v5 has no teams. A team key belongs to the organization of its team.
    pub fn organization(&self, key: &ApiKey) -> Option<String> {
        key.organization_id.clone().or_else(|| {
            let team = self.team(key.team_id.as_deref()?)?;
            Some(team.organization_id.clone())
        })
    }

    /// Everyone who could use the credentials of a team, in the order of `teams`.
    pub fn team_users(&self) -> Vec<BTreeSet<String>> {
        let of = |team: &Team| {
            let members = self.team_members.iter().filter(|m| m.owner_id == team.id);
            let keys = self
                .keys
                .iter()
                .filter(|k| k.team_id.as_ref() == Some(&team.id));
            members
                .map(|m| m.user_id.clone())
                .chain(keys.map(|k| k.user_id.clone()))
                .collect()
        };
        self.teams.iter().map(of).collect()
    }

    pub async fn import(
        &self,
        store: &Store,
        db: &DatabaseConnection,
        master: &MasterKey,
        suspended: &BTreeSet<String>,
        policies: &BTreeMap<String, String>,
        report: &mut Report,
    ) -> Result<()> {
        for user in &self.users {
            if user.id != ADMIN {
                store
                    .set_user_enabled(&user.id, user.enabled)
                    .await
                    .map_err(context("import user"))?;
            }
            let mut name = user.name.trim().to_owned();
            if user.id == ADMIN {
                name = ADMIN.to_owned();
            } else if name.is_empty() || name == ADMIN {
                name = user.id.clone();
                report.warn(format!("user {}: using ID as the login name", user.id));
            }
            let hash = user
                .password_hash
                .clone()
                .filter(|hash| hash.starts_with("$argon2id$"));
            if hash.is_none() && user.password_hash.is_some() {
                report.warn(format!(
                    "user {}: reset the password before signing in",
                    user.id
                ));
            }
            store
                .import_console_identity(&user.id, name.clone(), hash)
                .await
                .map_err(context("import username and password"))?;
            report.users.insert(user.id.clone(), name);
            report.migrated("users");
        }
        self.organizations(store, report).await?;
        self.oauth_clients(store, report).await?;
        self.keys(db, master, suspended, policies, report).await
    }

    async fn organizations(&self, store: &Store, report: &mut Report) -> Result<()> {
        let mut roles: BTreeMap<(&str, &str), Role> = BTreeMap::new();
        for member in &self.members {
            let role = match member.role.as_str() {
                "admin" => Role::Admin,
                _ => Role::Member,
            };
            roles.insert((&member.owner_id, &member.user_id), role);
            report.migrated("organization_members");
        }
        let mut added = BTreeSet::new();
        let mut join = |organization, user| {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                roles.entry((organization, user))
            {
                entry.insert(Role::Member);
                added.insert(format!("{user} in {organization}"));
            }
        };
        for member in &self.team_members {
            if let Some(team) = self.team(&member.owner_id) {
                join(&team.organization_id, &member.user_id);
            }
            report.migrated("team_members");
        }
        for key in &self.keys {
            let team = key.team_id.as_deref().and_then(|id| self.team(id));
            let organization = key.organization_id.as_deref();
            if let Some(id) = organization.or(team.map(|team| team.organization_id.as_str())) {
                join(id, &key.user_id);
            }
        }
        if !added.is_empty() {
            let added: Vec<_> = added.into_iter().collect();
            report.warn(format!(
                "organizations: made members because of a team or a key: {}",
                added.join(", ")
            ));
        }
        for organization in &self.organizations {
            store
                .create_organization(&organization.id, &organization.name, ADMIN)
                .await
                .map_err(context("import organization"))?;
            report
                .organizations
                .insert(organization.id.clone(), organization.name.clone());
            report.migrated("organizations");
        }
        if !self.organizations.is_empty() {
            report.warn(format!(
                "organizations: v5 needs an owner, which v4 did not have. It is {ADMIN:?}"
            ));
        }
        for ((organization, user), role) in roles {
            if user != ADMIN {
                store
                    .set_member(Operator::Platform, organization, user, role)
                    .await
                    .map_err(context("import organization member"))?;
            }
        }
        for team in &self.teams {
            report.migrated("teams");
            report.warn(format!(
                "team {}: is now a user group of organization {}, its keys are organization keys",
                team.id, team.organization_id
            ));
        }
        Ok(())
    }

    /// v4 clients were public and could use every flow it had.
    async fn oauth_clients(&self, store: &Store, report: &mut Report) -> Result<()> {
        for row in &self.clients {
            if row.deleted_at_ms.is_some() {
                report.skipped("oauth_clients", "deleted in v4");
                continue;
            }
            let client = Client {
                id: row.id.clone(),
                name: row.name.clone(),
                secret: None,
                redirect_uris: serde_json::from_str(&row.redirect_uris)
                    .map_err(|_| format!("OAuth client {}: malformed redirect URIs", row.id))?,
                grant_types: GRANTS.into(),
                scopes: vec![INFERENCE.into(), MODELS_READ.into(), MCP.into()],
                resources: Vec::new(),
                introspection: None,
            };
            if let Err(error) = check(&client) {
                report.skipped("oauth_clients", "refused by v5");
                report.warn(format!("OAuth client {}: left out: {error}", row.id));
                continue;
            }
            store
                .add_client(&client)
                .await
                .map_err(context("import OAuth client"))?;
            store
                .set_client_enabled(&row.id, row.enabled)
                .await
                .map_err(context("import OAuth client"))?;
            report.migrated("oauth_clients");
        }
        Ok(())
    }

    async fn keys(
        &self,
        db: &DatabaseConnection,
        master: &MasterKey,
        suspended: &BTreeSet<String>,
        policies: &BTreeMap<String, String>,
        report: &mut Report,
    ) -> Result<()> {
        let now = crate::bootstrap::now_ms();
        let mut unchecked = 0;
        for key in &self.keys {
            if key.kind != "user" {
                report.skipped("api_keys", "issued to an OAuth client, sign in again");
                continue;
            }
            let secret = match &key.secret {
                Some(sealed) => master.unseal(&key.id, sealed)?.as_str().map(str::to_owned),
                None => None,
            };
            let digest = match digest(key, secret.as_deref())? {
                Some(digest) => digest,
                None => {
                    unchecked += 1;
                    hex(&key.key_hash).ok_or("a v4 key hash is malformed")?
                }
            };
            let stopped = !key.enabled || suspended.contains(&key.id);
            let expires = if stopped {
                Some(SUSPENDED)
            } else {
                key.expires_at_ms
            };
            if !key.enabled {
                report.warn(format!(
                    "key {}: disabled in v4, imported as expired",
                    key.id
                ));
            }
            let hint = secret.as_deref().and_then(|secret| {
                let start = secret.char_indices().rev().nth(3)?.0;
                Some(secret[start..].to_owned())
            });
            let values = vec![
                key.id.clone().into(),
                digest.to_vec().into(),
                key.user_id.clone().into(),
                self.organization(key).into(),
                key.name.clone().into(),
                hint.unwrap_or_else(|| key.prefix.clone()).into(),
                now.into(),
                expires.into(),
                policies
                    .get(&key.id)
                    .map(String::as_str)
                    .or(key.management.then_some(MANAGEMENT))
                    .into(),
            ];
            execute(
                db,
                Statement::from_sql_and_values(
                    db.get_database_backend(),
                    "INSERT INTO gpmux_api_keys (id, digest, user_id, organization_id, name, \
                     hint, created_at_ms, expires_at_ms, policy_id, revoked) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, FALSE)",
                    values,
                ),
            )
            .await?;
            report.migrated("api_keys");
        }
        if unchecked > 0 {
            report.warn(format!(
                "api_keys: v4 did not keep {unchecked} keys in full. They work unless they were \
                 created by v3, whose keys were hashed without their prefix"
            ));
        }
        Ok(())
    }
}

/// v5 hashes the key as it is presented. v3 left out the prefix, so its keys
/// need a new digest, which takes the key itself.
fn digest(key: &ApiKey, secret: Option<&str>) -> Result<Option<[u8; 32]>> {
    let Some(secret) = secret else {
        return Ok(None);
    };
    let sha = |text: &str| -> [u8; 32] { Sha256::digest(text.as_bytes()).into() };
    let stored = hex(&key.key_hash).ok_or("a v4 key hash is malformed")?;
    let prefix = |text: &str| ["sk-", "at-"].into_iter().find(|p| text.starts_with(p));
    let bare = prefix(secret).map_or(secret, |p| &secret[p.len()..]);
    if bare != secret && sha(secret) == stored {
        return Ok(Some(stored));
    }
    if sha(bare) != stored {
        return Err(format!("the stored hash of key {} does not belong to it", key.id).into());
    }
    let shown = prefix(secret)
        .or_else(|| prefix(&key.prefix))
        .unwrap_or_default();
    Ok(Some(sha(&format!("{shown}{bare}"))))
}
