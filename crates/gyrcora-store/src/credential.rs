use crate::{Error, Result, Store, database, entity::credential};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect,
    QueryTrait, Statement,
};

/// An upstream credential, encrypted by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    pub id: String,
    pub ciphertext: Vec<u8>,
    pub version: i64,
}

impl Credential {
    fn from_row(row: credential::Model) -> Option<Self> {
        Some(Self {
            id: row.id,
            ciphertext: row.ciphertext?,
            version: row.version,
        })
    }
}

impl Store {
    /// Metadata for referenced, live credentials. Never loads ciphertext.
    pub async fn credential_versions(
        &self,
        ids: &[&str],
    ) -> Result<std::collections::BTreeMap<String, i64>> {
        use credential::Column::{Ciphertext, Id, Version};
        let mut versions = std::collections::BTreeMap::new();
        for batch in ids.chunks(1000) {
            let rows = credential::Entity::find()
                .select_only()
                .columns([Id, Version])
                .filter(Id.is_in(batch.iter().copied()))
                .filter(Ciphertext.is_not_null())
                .into_tuple::<(String, i64)>()
                .all(&self.db)
                .await
                .map_err(database)?;
            versions.extend(rows);
        }
        Ok(versions)
    }

    /// The ID and version of every live credential. Never loads ciphertext.
    pub async fn all_credential_versions(&self) -> Result<std::collections::BTreeMap<String, i64>> {
        use credential::Column::{Ciphertext, Id, Version};
        let rows = credential::Entity::find()
            .select_only()
            .columns([Id, Version])
            .filter(Ciphertext.is_not_null())
            .into_tuple::<(String, i64)>()
            .all(&self.db)
            .await
            .map_err(database)?;
        Ok(rows.into_iter().collect())
    }

    pub async fn credentials(&self) -> Result<Vec<Credential>> {
        let rows = credential::Entity::find()
            .filter(credential::Column::Ciphertext.is_not_null())
            .all(&self.db)
            .await
            .map_err(database)?;
        Ok(rows.into_iter().filter_map(Credential::from_row).collect())
    }

    pub async fn credential(&self, id: &str) -> Result<Option<Credential>> {
        let row = credential::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.and_then(Credential::from_row))
    }

    /// Create a credential, or reuse a deleted ID with a newer version. A
    /// refresh that began before deletion must never match the new credential.
    pub async fn insert_credential(
        &self,
        id: &str,
        ciphertext: Vec<u8>,
        now_ms: i64,
    ) -> Result<i64> {
        let statement = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            "INSERT INTO gyrcora_credentials (id, ciphertext, version, stored_at_ms)
             VALUES ($1, $2, 1, $3)
             ON CONFLICT (id) DO UPDATE SET ciphertext = excluded.ciphertext,
                 version = gyrcora_credentials.version + 1,
                 stored_at_ms = excluded.stored_at_ms
             WHERE gyrcora_credentials.ciphertext IS NULL
             RETURNING version",
            [id.into(), ciphertext.into(), now_ms.into()],
        );
        self.db
            .query_one_raw(statement)
            .await
            .map_err(database)?
            .ok_or(Error::Conflict)?
            .try_get("", "version")
            .map_err(database)
    }

    /// Replace the ciphertext read at `expected_version` and return the new
    /// version. After a conflict, reload: another instance may have refreshed it.
    pub async fn update_credential(
        &self,
        id: &str,
        expected_version: i64,
        ciphertext: Vec<u8>,
    ) -> Result<i64> {
        let version = expected_version.checked_add(1).ok_or(Error::Conflict)?;
        let updated = credential::Entity::update_many()
            .set(credential::ActiveModel {
                ciphertext: Set(Some(ciphertext)),
                version: Set(version),
                ..Default::default()
            })
            .filter(credential::Column::Id.eq(id))
            .filter(credential::Column::Ciphertext.is_not_null())
            .filter(credential::Column::Version.eq(expected_version))
            .exec(&self.db)
            .await
            .map_err(database)?;
        (updated.rows_affected == 1)
            .then_some(version)
            .ok_or(Error::Conflict)
    }

    /// The live credentials first stored before this time.
    pub async fn credentials_before(&self, stored_at_ms: i64) -> Result<Vec<String>> {
        use credential::Column::{Ciphertext, Id, StoredAtMs};
        let old = sea_orm::Condition::any()
            .add(StoredAtMs.lt(stored_at_ms))
            .add(StoredAtMs.is_null());
        credential::Entity::find()
            .select_only()
            .column(Id)
            .filter(Ciphertext.is_not_null())
            .filter(old)
            .into_tuple()
            .all(&self.db)
            .await
            .map_err(database)
    }

    /// Erase the secret, retaining only the ID and its last version.
    pub async fn delete_credential(&self, id: &str) -> Result<bool> {
        let deleted = credential::Entity::update_many()
            .set(credential::ActiveModel {
                ciphertext: Set(None),
                ..Default::default()
            })
            .filter(credential::Column::Id.eq(id))
            .filter(credential::Column::Ciphertext.is_not_null())
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(deleted.rows_affected == 1)
    }
}

impl Store {
    pub async fn channel_profiles_after(&self, revision: i64) -> Result<Vec<(i64, Vec<u8>)>> {
        use crate::entity::channel_profile::{Column, Entity};
        use sea_orm::QueryOrder;
        Ok(Entity::find()
            .filter(Column::Revision.gt(revision))
            .order_by_asc(Column::Revision)
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(|row| (row.revision, row.ciphertext))
            .collect())
    }

    pub async fn channel_profiles_since(&self, saved_at_ms: i64) -> Result<Vec<i64>> {
        use crate::entity::channel_profile::{Column, Entity};
        Entity::find()
            .select_only()
            .column(Column::Revision)
            .filter(Column::SavedAtMs.gte(saved_at_ms))
            .into_tuple()
            .all(&self.db)
            .await
            .map_err(database)
    }

    pub async fn append_channel_profile(
        &self,
        revision: i64,
        ciphertext: Vec<u8>,
        now_ms: i64,
    ) -> Result<()> {
        let row = crate::entity::channel_profile::Model {
            revision,
            ciphertext,
            saved_at_ms: Some(now_ms),
        };
        if !crate::insert_new(&self.db, row).await? {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// The latest one always stays, so that its revision is not used again.
    pub async fn delete_channel_profiles(&self, revisions: &[i64]) -> Result<()> {
        use crate::entity::channel_profile::{Column, Entity};
        let latest = Entity::find()
            .select_only()
            .expr(Column::Revision.max())
            .into_query();
        Entity::delete_many()
            .filter(Column::Revision.is_in(revisions.iter().copied()))
            .filter(Column::Revision.not_in_subquery(latest))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }
}

impl Store {
    pub async fn proxy_revision(&self, revision: i64) -> Result<Option<Vec<u8>>> {
        use crate::entity::proxy_revision::Entity;
        Ok(Entity::find_by_id(revision)
            .one(&self.db)
            .await
            .map_err(database)?
            .map(|row| row.ciphertext))
    }

    pub async fn insert_proxy(
        &self,
        revision: i64,
        ciphertext: Vec<u8>,
        now_ms: i64,
    ) -> Result<()> {
        let row = crate::entity::proxy_revision::Model {
            revision,
            ciphertext,
            saved_at_ms: Some(now_ms),
        };
        if !crate::insert_new(&self.db, row).await? {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub async fn proxies_before(&self, saved_at_ms: i64) -> Result<Vec<i64>> {
        use crate::entity::proxy_revision::{Column, Entity};
        let old = sea_orm::Condition::any()
            .add(Column::SavedAtMs.lt(saved_at_ms))
            .add(Column::SavedAtMs.is_null());
        Entity::find()
            .select_only()
            .column(Column::Revision)
            .filter(old)
            .into_tuple()
            .all(&self.db)
            .await
            .map_err(database)
    }

    pub async fn delete_proxies(&self, revisions: &[i64]) -> Result<()> {
        use crate::entity::proxy_revision::{Column, Entity};
        Entity::delete_many()
            .filter(Column::Revision.is_in(revisions.iter().copied()))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }
}
