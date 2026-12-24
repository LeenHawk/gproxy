use crate::{
    Error, Result, Store, database,
    entity::{config, config_history},
    insert_new,
};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter,
    QueryOrder, QuerySelect, QueryTrait, Statement,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::UNIX_EPOCH;

const ROW: i32 = 1;

// SQLite needs the WHERE to tell ON CONFLICT from a join.
const ARCHIVE: &str = "
INSERT INTO gpmux_config_history (revision, author, reason, created_at_ms, data)
SELECT revision, $1, $2, $3, data FROM gpmux_config WHERE id = 1
ON CONFLICT (revision) DO NOTHING";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSnapshot<T> {
    pub revision: i64,
    pub value: T,
}

/// Who published a revision, when and why. Author and reason are empty if the
/// publisher gave none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromQueryResult)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ConfigRevision {
    pub revision: i64,
    pub author: String,
    pub reason: String,
    pub created_at_ms: i64,
}

impl Store {
    /// The current configuration, or None before the first save.
    pub async fn load_config<T: DeserializeOwned>(&self) -> Result<Option<ConfigSnapshot<T>>> {
        self.config_after(0).await
    }

    /// Check the revision and load only a changed document in a single query.
    pub async fn config_after<T: DeserializeOwned>(
        &self,
        applied: i64,
    ) -> Result<Option<ConfigSnapshot<T>>> {
        let row = config::Entity::find_by_id(ROW)
            .filter(config::Column::Revision.gt(applied))
            .one(&self.db)
            .await
            .map_err(database)?;
        row.map(|row| {
            Ok(ConfigSnapshot {
                revision: row.revision,
                value: serde_json::from_str(&row.data)?,
            })
        })
        .transpose()
    }

    /// Cheap check for changes by other instances. 0 before the first save.
    pub async fn config_revision(&self) -> Result<i64> {
        let revision = config::Entity::find_by_id(ROW)
            .select_only()
            .column(config::Column::Revision)
            .into_tuple::<i64>()
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(revision.unwrap_or(0))
    }

    /// [`Store::publish_config`] without an author or reason, at the current time.
    pub async fn save_config<T: Serialize>(
        &self,
        expected_revision: i64,
        value: &T,
    ) -> Result<i64> {
        let now_ms = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
        self.publish_config(expected_revision, value, "", "", now_ms)
            .await
    }

    /// Replace the configuration read at `expected_revision`, append it to the
    /// history and return the new revision. Pass 0 for the first one. To roll
    /// back, publish the value of an old revision again.
    pub async fn publish_config<T: Serialize>(
        &self,
        expected_revision: i64,
        value: &T,
        author: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<i64> {
        let data = serde_json::to_string(value)?;
        let revision = expected_revision.checked_add(1).ok_or(Error::Conflict)?;
        let tx = self.begin().await?;
        let saved = if expected_revision == 0 {
            let row = config::Model {
                id: ROW,
                revision,
                data,
            };
            insert_new(&tx, row).await?
        } else {
            let updated = config::Entity::update_many()
                .set(config::ActiveModel {
                    revision: Set(revision),
                    data: Set(data),
                    ..Default::default()
                })
                .filter(config::Column::Id.eq(ROW))
                .filter(config::Column::Revision.eq(expected_revision))
                .exec(&tx)
                .await
                .map_err(database)?;
            updated.rows_affected == 1
        };
        if !saved {
            return Err(Error::Conflict);
        }
        archive(&tx, author, reason, now_ms).await?;
        tx.commit().await.map_err(database)?;
        Ok(revision)
    }

    /// The document published as `revision`.
    pub async fn config_at<T: DeserializeOwned>(
        &self,
        revision: i64,
    ) -> Result<Option<ConfigSnapshot<T>>> {
        let data = config_history::Entity::find_by_id(revision)
            .select_only()
            .column(config_history::Column::Data)
            .into_tuple::<String>()
            .one(&self.db)
            .await
            .map_err(database)?;
        data.map(|data| {
            Ok(ConfigSnapshot {
                revision,
                value: serde_json::from_str(&data)?,
            })
        })
        .transpose()
    }

    /// Published revisions, newest first. Pass the last one of a page as
    /// `before` to get the next page.
    pub async fn config_history(
        &self,
        before: Option<i64>,
        limit: u64,
    ) -> Result<Vec<ConfigRevision>> {
        use config_history::Column;
        config_history::Entity::find()
            .select_only()
            .columns([
                Column::Revision,
                Column::Author,
                Column::Reason,
                Column::CreatedAtMs,
            ])
            .apply_if(before, |query, before| {
                query.filter(Column::Revision.lt(before))
            })
            .order_by_desc(Column::Revision)
            .limit(limit)
            .into_model()
            .all(&self.db)
            .await
            .map_err(database)
    }
}

/// Copy the current document into the history unless it is already there.
pub(crate) async fn archive(
    db: &impl ConnectionTrait,
    author: &str,
    reason: &str,
    now_ms: i64,
) -> Result<()> {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        ARCHIVE,
        [author.into(), reason.into(), now_ms.into()],
    ))
    .await
    .map_err(database)?;
    Ok(())
}
