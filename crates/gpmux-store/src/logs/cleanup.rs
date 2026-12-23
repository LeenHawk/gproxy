use super::{
    LogStore,
    entity::{garbage, link, record},
    object,
};
use crate::{Result, database, insert_new};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect, Statement,
    sea_query::Expr,
};

const BATCH: u64 = 500;
/// Larger, because every round scans the blobs again.
const COLLECT_BATCH: i64 = 5000;

const PRUNE_BODIES: &str = "
UPDATE gpmux_log_bodies SET root_id = NULL, state = 'pruned'
WHERE root_id IS NOT NULL AND record_id IN (
    SELECT id FROM gpmux_log_records
    WHERE ended_at_ms < $1)";

const PRUNE_RECORDS: &str = "
DELETE FROM gpmux_log_records WHERE id IN (
    SELECT id FROM gpmux_log_records
    WHERE ended_at_ms < $1
    LIMIT $2)";

const PRUNE_LINKS: &str = "
DELETE FROM gpmux_log_links
WHERE NOT EXISTS (SELECT 1 FROM gpmux_log_records r WHERE r.id = gpmux_log_links.downstream_id)
  AND NOT EXISTS (SELECT 1 FROM gpmux_log_records r WHERE r.id = gpmux_log_links.upstream_id)";

const COLLECT_BLOBS: &str = "
DELETE FROM gpmux_log_blobs WHERE id IN (
    SELECT b.id FROM gpmux_log_blobs b
    WHERE NOT EXISTS (SELECT 1 FROM gpmux_log_blob_refs r WHERE r.child_id = b.id)
      AND NOT EXISTS (SELECT 1 FROM gpmux_log_bodies d WHERE d.root_id = b.id)
    LIMIT $1)
RETURNING object";

/// Removal has three steps: records or bodies, then blobs nothing refers to,
/// then objects. Each can run from any instance and be repeated at any time.
impl LogStore {
    /// Delete one record with its bodies and links. Returns whether it existed.
    pub async fn delete_record(&self, id: &str) -> Result<bool> {
        let tx = self.store.begin().await?;
        let deleted = record::Entity::delete_by_id(id)
            .exec(&tx)
            .await
            .map_err(database)?;
        link::Entity::delete_many()
            .filter(
                Condition::any()
                    .add(link::Column::DownstreamId.eq(id))
                    .add(link::Column::UpstreamId.eq(id)),
            )
            .exec(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(deleted.rows_affected == 1)
    }

    /// Drop the content of bodies whose exchange ended before `before_ms`, and
    /// keep the metadata. Open exchanges are untouched.
    pub async fn prune_bodies(&self, before_ms: i64) -> Result<u64> {
        self.execute(PRUNE_BODIES, [before_ms.into()]).await
    }

    /// Delete the records that ended before `before_ms`.
    pub async fn prune_records(&self, before_ms: i64) -> Result<u64> {
        let mut total = 0;
        loop {
            let values = [before_ms.into(), (BATCH as i64).into()];
            let deleted = self.execute(PRUNE_RECORDS, values).await?;
            total += deleted;
            if deleted < BATCH {
                break;
            }
        }
        self.execute(PRUNE_LINKS, []).await?;
        Ok(total)
    }

    /// Delete blobs that no body refers to. This only changes the database;
    /// media is queued for [`LogStore::delete_objects`].
    pub async fn collect_blobs(&self, now_ms: i64) -> Result<u64> {
        let mut total = 0;
        loop {
            let tx = self.begin(true).await?;
            let rows = tx
                .query_all_raw(Statement::from_sql_and_values(
                    tx.get_database_backend(),
                    COLLECT_BLOBS,
                    [COLLECT_BATCH.into()],
                ))
                .await
                .map_err(database)?;
            for row in &rows {
                let object: Option<String> = row.try_get("", "object").map_err(database)?;
                if let Some(object) = object {
                    let row = garbage::Model {
                        object,
                        delete_after_ms: now_ms,
                        claimed: false,
                    };
                    insert_new(&tx, row).await?;
                }
            }
            tx.commit().await.map_err(database)?;
            // Deleting a parent can release its children for the next round.
            if rows.is_empty() {
                return Ok(total);
            }
            total += rows.len() as u64;
        }
    }

    /// Delete queued objects and abandoned uploads from the object store. An
    /// object that cannot be deleted stays queued, and the first such error is
    /// returned after the others were tried.
    pub async fn delete_objects(&self, now_ms: i64) -> Result<u64> {
        // A claimed object can no longer be committed by its uploader.
        garbage::Entity::update_many()
            .col_expr(garbage::Column::Claimed, Expr::value(true))
            .filter(garbage::Column::DeleteAfterMs.lte(now_ms))
            .exec(&self.store.db)
            .await
            .map_err(database)?;
        let names: Vec<String> = garbage::Entity::find()
            .select_only()
            .column(garbage::Column::Object)
            .filter(garbage::Column::Claimed.eq(true))
            .into_tuple()
            .all(&self.store.db)
            .await
            .map_err(database)?;
        let mut deleted = 0;
        let mut failed = None;
        for name in names {
            if let Err(error) = self.objects.delete(&name).await {
                failed.get_or_insert(error);
                continue;
            }
            garbage::Entity::delete_by_id(name)
                .exec(&self.store.db)
                .await
                .map_err(database)?;
            deleted += 1;
        }
        failed.map_or(Ok(deleted), |error| Err(object(error)))
    }

    async fn execute(
        &self,
        sql: &str,
        values: impl IntoIterator<Item = sea_orm::Value>,
    ) -> Result<u64> {
        let db = &self.store.db;
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map_err(database)?;
        Ok(result.rows_affected())
    }
}
