use crate::{Error, Result, Store, database, entity::config, insert_new};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::{Serialize, de::DeserializeOwned};

const ROW: i32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSnapshot<T> {
    pub revision: i64,
    pub value: T,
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

    /// Replace the configuration read at `expected_revision` and return the new
    /// revision. Pass 0 for the first one.
    pub async fn save_config<T: Serialize>(
        &self,
        expected_revision: i64,
        value: &T,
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
        tx.commit().await.map_err(database)?;
        Ok(revision)
    }
}
