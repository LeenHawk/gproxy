use super::{
    Account, Error, Operator, Result, digest,
    entity::key::{ActiveModel, Column, Entity, Model},
    grant::revoke_grants,
    hold,
};
use crate::{Store, database};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult,
    IntoActiveModel, QueryFilter, QueryOrder, QuerySelect,
};
use serde::{Deserialize, Serialize};

/// Codex takes a key with [`At`](Self::At) for a personal access token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum KeyPrefix {
    #[default]
    #[serde(rename = "sk-")]
    Sk,
    #[serde(rename = "at-")]
    At,
}

impl KeyPrefix {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sk => "sk-",
            Self::At => "at-",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        [Self::Sk, Self::At]
            .into_iter()
            .find(|prefix| key.starts_with(prefix.as_str()))
    }
}

/// A key without its secret. Revoked keys are kept for past usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromQueryResult)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Key {
    pub id: String,
    pub user_id: String,
    pub organization_id: Option<String>,
    pub name: String,
    /// The prefix and the last characters of the current secret.
    pub hint: String,
    pub policy_id: Option<String>,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub revoked: bool,
    /// Whether the secret was kept, encrypted.
    pub kept: bool,
}

/// Encrypts the secret of the key with this ID. None keeps no copy.
pub type SealKey<'a> = &'a (dyn Fn(&str, &str) -> Option<Vec<u8>> + Sync);

/// What can be changed after a key is issued.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct KeySettings {
    pub name: String,
    /// A policy that narrows what the account may do.
    pub policy_id: Option<String>,
    pub expires_at_ms: Option<i64>,
}

/// Filters are combined. Keys are returned with the newest first.
#[derive(Debug, Clone, Copy)]
pub struct KeyQuery<'a> {
    pub user_id: Option<&'a str>,
    pub scope: crate::UsageScope<'a>,
    /// `created_at_ms` and `id` of the last key of the previous page.
    pub before: Option<(i64, &'a str)>,
    pub limit: u64,
}

impl Default for KeyQuery<'_> {
    fn default() -> Self {
        Self {
            user_id: None,
            scope: crate::UsageScope::All,
            before: None,
            limit: 100,
        }
    }
}

/// Users manage their own keys and the platform manages all. Any other key,
/// and one that was revoked, is reported as [`Error::NotFound`].
impl Store {
    /// Returns the secret, which is only kept sealed.
    pub async fn create_key(
        &self,
        account: &Account,
        prefix: KeyPrefix,
        settings: KeySettings,
        now_ms: i64,
        seal: SealKey<'_>,
    ) -> Result<(Key, String)> {
        let secret = new_secret(prefix)?;
        self.adopt_key(account, secret, settings, now_ms, seal)
            .await
    }

    /// Like [`create_key`](Self::create_key), with a secret chosen elsewhere.
    pub async fn adopt_key(
        &self,
        account: &Account,
        secret: String,
        settings: KeySettings,
        now_ms: i64,
        seal: SealKey<'_>,
    ) -> Result<(Key, String)> {
        let id = format!("key_{}", random::<16>()?);
        let sealed = seal(&id, &secret);
        let key = Key {
            id,
            user_id: account.user_id.clone(),
            organization_id: account.organization_id.clone(),
            name: settings.name,
            hint: hint(&secret),
            policy_id: settings.policy_id,
            created_at_ms: now_ms,
            expires_at_ms: settings.expires_at_ms,
            revoked: false,
            kept: sealed.is_some(),
        };
        let row = Model {
            id: key.id.clone(),
            digest: digest(&secret).to_vec(),
            user_id: key.user_id.clone(),
            organization_id: key.organization_id.clone(),
            name: key.name.clone(),
            hint: key.hint.clone(),
            policy_id: key.policy_id.clone(),
            created_at_ms: key.created_at_ms,
            expires_at_ms: key.expires_at_ms,
            revoked: false,
            sealed,
        };
        let tx = self.begin().await?;
        hold(&tx, account, None).await?;
        Entity::insert(row.into_active_model())
            .exec_without_returning(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok((key, secret))
    }

    /// Replace the secret and return it. The old one stops working at once,
    /// the ID, settings and grants stay.
    pub async fn rotate_key(
        &self,
        operator: Operator<'_>,
        id: &str,
        seal: SealKey<'_>,
    ) -> Result<String> {
        let key = self.key_info(id).await?.ok_or(Error::NotFound)?;
        let secret = new_secret(KeyPrefix::of(&key.hint).unwrap_or_default())?;
        let change = ActiveModel {
            digest: Set(digest(&secret).to_vec()),
            hint: Set(hint(&secret)),
            sealed: Set(seal(id, &secret)),
            ..Default::default()
        };
        change_key(&self.db, operator, id, change).await?;
        Ok(secret)
    }

    pub async fn update_key(
        &self,
        operator: Operator<'_>,
        id: &str,
        settings: KeySettings,
    ) -> Result<()> {
        let change = ActiveModel {
            name: Set(settings.name),
            policy_id: Set(settings.policy_id),
            expires_at_ms: Set(settings.expires_at_ms),
            ..Default::default()
        };
        change_key(&self.db, operator, id, change).await
    }

    /// Revoke a key for good, with the grants bound to it.
    pub async fn revoke_key(&self, operator: Operator<'_>, id: &str) -> Result<()> {
        let change = ActiveModel {
            revoked: Set(true),
            sealed: Set(None),
            ..Default::default()
        };
        let tx = self.begin().await?;
        change_key(&tx, operator, id, change).await?;
        revoke_grants(
            &tx,
            "SELECT grant_id FROM gproxy_grant_bindings WHERE key_id = $1",
            [id.into()],
        )
        .await?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    /// Only public metadata is returned, never the digest.
    pub async fn key_info(&self, id: &str) -> crate::Result<Option<Key>> {
        Entity::find_by_id(id)
            .expr_as(Column::Sealed.is_not_null(), "kept")
            .into_model()
            .one(&self.db)
            .await
            .map_err(database)
    }

    /// The sealed secret of a key that still works.
    pub async fn sealed_key(&self, id: &str) -> crate::Result<Option<Vec<u8>>> {
        let sealed: Option<Option<Vec<u8>>> = Entity::find_by_id(id)
            .select_only()
            .column(Column::Sealed)
            .filter(Column::Revoked.eq(false))
            .into_tuple()
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(sealed.flatten())
    }

    /// Restrict the query to what the caller may see. An organization role
    /// does not imply access to the keys of other members.
    pub async fn keys(&self, query: KeyQuery<'_>) -> crate::Result<Vec<Key>> {
        let mut condition =
            Condition::all().add_option(query.user_id.map(|id| Column::UserId.eq(id)));
        condition = match query.scope {
            crate::UsageScope::All => condition,
            crate::UsageScope::Personal => condition.add(Column::OrganizationId.is_null()),
            crate::UsageScope::Organization(org) => condition.add(Column::OrganizationId.eq(org)),
        };
        if let Some((created_at_ms, id)) = query.before {
            condition = condition.add(
                Condition::any()
                    .add(Column::CreatedAtMs.lt(created_at_ms))
                    .add(
                        Condition::all()
                            .add(Column::CreatedAtMs.eq(created_at_ms))
                            .add(Column::Id.lt(id)),
                    ),
            );
        }
        Entity::find()
            .expr_as(Column::Sealed.is_not_null(), "kept")
            .filter(condition)
            .order_by_desc(Column::CreatedAtMs)
            .order_by_desc(Column::Id)
            .limit(query.limit)
            .into_model()
            .all(&self.db)
            .await
            .map_err(database)
    }
}

async fn change_key(
    db: &impl ConnectionTrait,
    operator: Operator<'_>,
    id: &str,
    change: ActiveModel,
) -> Result<()> {
    let mut update = Entity::update_many()
        .set(change)
        .filter(Column::Id.eq(id))
        .filter(Column::Revoked.eq(false));
    if let Operator::User(user_id) = operator {
        update = update.filter(Column::UserId.eq(user_id));
    }
    let updated = update.exec(db).await.map_err(database)?;
    (updated.rows_affected == 1)
        .then_some(())
        .ok_or(Error::NotFound)
}

fn random<const N: usize>() -> Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn new_secret(prefix: KeyPrefix) -> Result<String> {
    Ok(format!("{}{}", prefix.as_str(), random::<32>()?))
}

/// Shortens a key for display.
pub fn hint(secret: &str) -> String {
    let prefix = KeyPrefix::of(secret).map_or("", KeyPrefix::as_str);
    let start = secret.char_indices().rev().nth(3).map_or(0, |(at, _)| at);
    format!("{prefix}…{}", &secret[start..])
}
