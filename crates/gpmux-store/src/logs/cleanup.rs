use super::{
    LogStore,
    entity::{blob, blob_ref, garbage, link, record},
    execute, object, placeholders, query, unsigned,
    write::insert_all,
};
use crate::{Result, database};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect, sea_query::Expr,
};

const BATCH: usize = 500;
/// Larger, because every round scans the blobs again.
const COLLECT_BATCH: i64 = 5000;

/// A turn is kept as long as its connection is open.
const CLOSED: &str = "
r.ended_at_ms < $1 AND NOT EXISTS (
    SELECT 1 FROM gpmux_log_records c WHERE c.id = r.connection_id AND c.ended_at_ms IS NULL)";

const UNUSED: &str = "
NOT EXISTS (SELECT 1 FROM gpmux_log_blob_refs r WHERE r.child_id = b.id)
AND NOT EXISTS (SELECT 1 FROM gpmux_log_bodies d WHERE d.root_id = b.id)
AND NOT EXISTS (SELECT 1 FROM gpmux_log_segments s WHERE s.root_id = b.id)";

const PRUNE_LINKS: &str = "
DELETE FROM gpmux_log_links
WHERE NOT EXISTS (SELECT 1 FROM gpmux_log_records r WHERE r.id = gpmux_log_links.downstream_id)
  AND NOT EXISTS (SELECT 1 FROM gpmux_log_records r WHERE r.id = gpmux_log_links.upstream_id)";

/// A closed record that still has content.
struct Candidate {
    id: String,
    ended_at_ms: i64,
    /// Observed on the wire.
    size: u64,
}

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
    /// keep the metadata. Open exchanges and the turns of open connections are
    /// untouched. A body saved in segments counts once for each.
    pub async fn prune_bodies(&self, before_ms: i64) -> Result<u64> {
        let mut total = 0;
        let mut after = (i64::MIN, String::new());
        loop {
            let page = self.candidates(before_ms, &after).await?;
            let Some(last) = page.last() else {
                return Ok(total);
            };
            after = (last.ended_at_ms, last.id.clone());
            let ids = page.into_iter().map(|record| record.id).collect();
            let tx = self.begin(true).await?;
            total += take_content(&tx, ids).await?.len() as u64;
            tx.commit().await.map_err(database)?;
        }
    }

    /// Drop the content of the exchanges that ended first until the rest takes
    /// at most `max_bytes`, see [`StorageStats`](super::StorageStats). Returns
    /// the same count as [`LogStore::prune_bodies`] and also deletes the blobs
    /// and objects. Open exchanges can keep the total above the limit.
    pub async fn prune_to_bytes(&self, max_bytes: u64, now_ms: i64) -> Result<u64> {
        if self.stored_bytes().await? <= max_bytes {
            return Ok(0);
        }
        self.collect_blobs(now_ms).await?;
        let count = self.trim_to_bytes(max_bytes, now_ms).await?;
        self.delete_objects(now_ms).await?;
        Ok(count)
    }

    pub(super) async fn trim_to_bytes(&self, max_bytes: u64, now_ms: i64) -> Result<u64> {
        let mut total = 0;
        let mut after = (i64::MIN, String::new());
        loop {
            // Writers continue, and other instances may prune at the same time.
            let mut excess = self.stored_bytes().await?.saturating_sub(max_bytes);
            if excess == 0 {
                break;
            }
            let mut page = self
                .candidates(i64::MAX, &after)
                .await?
                .into_iter()
                .peekable();
            if page.peek().is_none() {
                break;
            }
            while excess > 0 && page.peek().is_some() {
                // Records rarely free more than their size on the wire, so
                // these stop short of the limit. The next round continues.
                let mut ids = Vec::new();
                let mut size = 0;
                while size < excess
                    && let Some(record) = page.next()
                {
                    size += record.size;
                    after = (record.ended_at_ms, record.id.clone());
                    ids.push(record.id);
                }
                let tx = self.begin(true).await?;
                let roots = take_content(&tx, ids).await?;
                let count = roots.len() as u64;
                excess = excess.saturating_sub(release(&tx, roots, now_ms).await?);
                tx.commit().await.map_err(database)?;
                if count == 0 {
                    break;
                }
                total += count;
            }
        }
        Ok(total)
    }

    /// Reclaim unfinished records only beyond the explicit host lifetime.
    pub(super) async fn prune_abandoned(&self, before_ms: i64) -> Result<u64> {
        let tx = self.begin(true).await?;
        let deleted = execute(
            &tx,
            "DELETE FROM gpmux_log_records WHERE ended_at_ms IS NULL AND started_at_ms < $1",
            vec![before_ms.into()],
        )
        .await?;
        if deleted > 0 {
            execute(&tx, PRUNE_LINKS, vec![]).await?;
        }
        tx.commit().await.map_err(database)?;
        Ok(deleted)
    }

    /// Delete the records that ended before `before_ms`, except the turns of
    /// open connections.
    pub async fn prune_records(&self, before_ms: i64) -> Result<u64> {
        let sql = format!(
            "DELETE FROM gpmux_log_records WHERE id IN (
                SELECT r.id FROM gpmux_log_records r WHERE {CLOSED} LIMIT $2)"
        );
        let mut total = 0;
        loop {
            let tx = self.begin(true).await?;
            let values = vec![before_ms.into(), (BATCH as i64).into()];
            let deleted = execute(&tx, &sql, values).await?;
            tx.commit().await.map_err(database)?;
            total += deleted;
            if deleted < BATCH as u64 {
                break;
            }
        }
        execute(&self.store.db, PRUNE_LINKS, Vec::new()).await?;
        Ok(total)
    }

    /// Delete blobs that no body refers to. This only changes the database;
    /// media is queued for [`LogStore::delete_objects`].
    pub async fn collect_blobs(&self, now_ms: i64) -> Result<u64> {
        let sql = format!(
            "DELETE FROM gpmux_log_blobs WHERE id IN (
                SELECT b.id FROM gpmux_log_blobs b WHERE {UNUSED} LIMIT $1)
            RETURNING object"
        );
        let mut total = 0;
        loop {
            let tx = self.begin(true).await?;
            let rows = query(&tx, &sql, vec![COLLECT_BATCH.into()]).await?;
            let mut objects = Vec::new();
            for row in &rows {
                let object: Option<String> = row.try_get("", "object").map_err(database)?;
                objects.extend(object);
            }
            queue(&tx, objects, now_ms).await?;
            tx.commit().await.map_err(database)?;
            // Deleting a parent can release its children for the next round.
            if rows.is_empty() {
                return Ok(total);
            }
            total += rows.len() as u64;
        }
    }

    /// The next closed records with content, in the order they ended.
    async fn candidates(&self, before_ms: i64, after: &(i64, String)) -> Result<Vec<Candidate>> {
        let sql = format!(
            "SELECT r.id AS id, r.ended_at_ms AS ended_at_ms,
                CAST(COALESCE((SELECT SUM(b.size) FROM gpmux_log_bodies b
                        WHERE b.record_id = r.id AND b.root_id IS NOT NULL), 0)
                    + COALESCE((SELECT SUM(s.size) FROM gpmux_log_segments s
                        WHERE s.record_id = r.id AND s.root_id IS NOT NULL), 0)
                    AS BIGINT) AS size
            FROM gpmux_log_records r
            WHERE {CLOSED} AND (r.ended_at_ms, r.id) > ($2, $3) AND (
                EXISTS (SELECT 1 FROM gpmux_log_bodies b
                    WHERE b.record_id = r.id AND b.root_id IS NOT NULL)
                OR EXISTS (SELECT 1 FROM gpmux_log_segments s
                    WHERE s.record_id = r.id AND s.root_id IS NOT NULL))
            ORDER BY r.ended_at_ms, r.id
            LIMIT $4"
        );
        let values = vec![
            before_ms.into(),
            after.0.into(),
            after.1.as_str().into(),
            (BATCH as i64).into(),
        ];
        let rows = query(&self.store.db, &sql, values).await?;
        rows.iter()
            .map(|row| {
                Ok(Candidate {
                    id: row.try_get("", "id").map_err(database)?,
                    ended_at_ms: row.try_get("", "ended_at_ms").map_err(database)?,
                    size: unsigned(row, "size")?,
                })
            })
            .collect()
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
}

/// Mark all content of the records as pruned and return its roots.
async fn take_content(tx: &impl ConnectionTrait, ids: Vec<String>) -> Result<Vec<Vec<u8>>> {
    let list = placeholders(ids.len());
    let ids: Vec<sea_orm::Value> = ids.into_iter().map(Into::into).collect();
    let mut roots = Vec::new();
    for table in ["gpmux_log_bodies", "gpmux_log_segments"] {
        let content = format!("root_id IS NOT NULL AND record_id IN ({list})");
        let select = format!("SELECT root_id FROM {table} WHERE {content}");
        for row in query(tx, &select, ids.clone()).await? {
            roots.push(row.try_get("", "root_id").map_err(database)?);
        }
        let update = format!("UPDATE {table} SET root_id = NULL, state = 'pruned' WHERE {content}");
        execute(tx, &update, ids.clone()).await?;
    }
    Ok(roots)
}

/// Delete those of the blobs that nothing refers to, then their children in the
/// same way. Returns the size of what was deleted.
async fn release(tx: &impl ConnectionTrait, mut pending: Vec<Vec<u8>>, now_ms: i64) -> Result<u64> {
    let mut freed = 0;
    let mut objects = Vec::new();
    while !pending.is_empty() {
        let ids = pending.split_off(pending.len().saturating_sub(BATCH));
        let sql = format!(
            "SELECT b.id AS id, b.object AS object,
                CAST(COALESCE(length(b.data), b.raw_size, 0) AS BIGINT) AS size
            FROM gpmux_log_blobs b WHERE b.id IN ({}) AND {UNUSED}",
            placeholders(ids.len())
        );
        let ids = ids.into_iter().map(Into::into).collect();
        let mut unused: Vec<Vec<u8>> = Vec::new();
        for row in query(tx, &sql, ids).await? {
            unused.push(row.try_get("", "id").map_err(database)?);
            let object: Option<String> = row.try_get("", "object").map_err(database)?;
            objects.extend(object);
            freed += unsigned(&row, "size")?;
        }
        if unused.is_empty() {
            continue;
        }
        let children: Vec<Vec<u8>> = blob_ref::Entity::find()
            .select_only()
            .column(blob_ref::Column::ChildId)
            .distinct()
            .filter(blob_ref::Column::ParentId.is_in(unused.iter().cloned()))
            .into_tuple()
            .all(tx)
            .await
            .map_err(database)?;
        pending.extend(children);
        blob::Entity::delete_many()
            .filter(blob::Column::Id.is_in(unused))
            .exec(tx)
            .await
            .map_err(database)?;
    }
    queue(tx, objects, now_ms).await?;
    Ok(freed)
}

/// Hand objects over to [`LogStore::delete_objects`].
async fn queue(tx: &impl ConnectionTrait, objects: Vec<String>, now_ms: i64) -> Result<()> {
    let rows = objects
        .into_iter()
        .map(|object| garbage::Model {
            object,
            delete_after_ms: now_ms,
            claimed: false,
        })
        .collect();
    insert_all::<garbage::Entity>(tx, rows).await
}
