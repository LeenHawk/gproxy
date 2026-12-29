//! Console sign-ins. Only the digest of a token is stored.
use super::entity::session::{Column, Entity, Model};
use crate::{Result, Store, database, insert_new};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

impl Store {
    pub async fn start_session(
        &self,
        digest: [u8; 32],
        user_id: String,
        expires_at_ms: i64,
    ) -> Result<()> {
        let row = Model {
            digest: digest.into(),
            user_id,
            expires_at_ms,
        };
        insert_new(&self.db, row).await.map(drop)
    }

    /// The user of an unexpired session. The caller checks the account.
    pub async fn session_user(&self, digest: &[u8; 32], now_ms: i64) -> Result<Option<String>> {
        let row = Entity::find_by_id(digest.to_vec())
            .filter(Column::ExpiresAtMs.gt(now_ms))
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.map(|row| row.user_id))
    }

    /// Returns whether the session existed.
    pub async fn end_session(&self, digest: &[u8; 32]) -> Result<bool> {
        let deleted = Entity::delete_by_id(digest.to_vec())
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(deleted.rows_affected == 1)
    }

    /// End every session of a user except `keep`.
    pub async fn end_sessions(&self, user_id: &str, keep: Option<&[u8; 32]>) -> Result<()> {
        let mut delete = Entity::delete_many().filter(Column::UserId.eq(user_id));
        if let Some(digest) = keep {
            delete = delete.filter(Column::Digest.ne(digest.to_vec()));
        }
        delete.exec(&self.db).await.map_err(database)?;
        Ok(())
    }

    pub async fn prune_sessions(&self, now_ms: i64) -> Result<()> {
        Entity::delete_many()
            .filter(Column::ExpiresAtMs.lte(now_ms))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }
}
