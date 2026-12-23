use super::{
    LogStore,
    entity::{blob, blob_ref, body, garbage, link, segment},
    execute, object, to_name,
};
use crate::{Error, Result, database, insert_new};
use gpmux_observability::{Blob, BlobData, BlobId, EncodedBody, Encoding, Exchange, Record, Side};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, IntoActiveModel, QueryFilter,
    QuerySelect, sea_query::OnConflict,
};
use std::collections::{BTreeMap, BTreeSet};

/// An ended record is final: a late write of its start changes nothing.
const SAVE_RECORD: &str = "
INSERT INTO gpmux_log_records
    (id, side, user_id, key_id, connection_id, started_at_ms, ended_at_ms,
     operation, model, provider, credential_id, outcome, status, data, organization_id, grant_id)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
ON CONFLICT (id) DO UPDATE SET
    ended_at_ms = excluded.ended_at_ms,
    operation = excluded.operation,
    model = excluded.model,
    provider = excluded.provider,
    credential_id = excluded.credential_id,
    outcome = excluded.outcome,
    status = excluded.status,
    data = excluded.data
WHERE gpmux_log_records.side = excluded.side
    AND gpmux_log_records.user_id IS NOT DISTINCT FROM excluded.user_id
    AND gpmux_log_records.organization_id IS NOT DISTINCT FROM excluded.organization_id
    AND gpmux_log_records.grant_id IS NOT DISTINCT FROM excluded.grant_id
    AND gpmux_log_records.key_id IS NOT DISTINCT FROM excluded.key_id
    AND gpmux_log_records.connection_id IS NOT DISTINCT FROM excluded.connection_id
    AND gpmux_log_records.started_at_ms = excluded.started_at_ms
    AND (gpmux_log_records.ended_at_ms IS NULL OR excluded.ended_at_ms IS NOT NULL)";

/// An upload that is not committed within this time is treated as abandoned.
const UPLOAD_MS: i64 = 60 * 60 * 1000;

const BATCH: usize = 1000;

/// Everything that is saved together.
#[derive(Debug, Clone, Copy)]
pub struct LogWrite<'a> {
    pub record: &'a Record,
    /// Records on the other side. They may be saved later or not at all.
    pub links: &'a [String],
    pub bodies: &'a [EncodedBody],
}

impl LogStore {
    /// Save a record with its links and bodies in one transaction. Repeating a
    /// call is harmless. A record can be saved when it starts and again when it
    /// ends; links and bodies of earlier calls stay. A stream can be saved in
    /// segments. The first one that arrives under a number is final, except that
    /// segment zero can be replaced until it is pruned.
    ///
    /// Media is uploaded first. If the call fails, `delete_objects` removes the
    /// uploads an hour later.
    pub async fn save(&self, write: LogWrite<'_>, now_ms: i64) -> Result<()> {
        self.save_batch(&[write], now_ms).await
    }

    /// Like [`LogStore::save`] for several writes in one transaction. Either all
    /// are saved or none. Writes of the same record apply in the given order.
    pub async fn save_batch(&self, writes: &[LogWrite<'_>], now_ms: i64) -> Result<()> {
        if writes.is_empty() {
            return Ok(());
        }
        for write in writes {
            let scope = write.record.scope();
            if write.bodies.iter().any(|b| b.scope() != &scope) {
                return Err(Error::Conflict);
            }
        }
        // Concurrent batches lock their records in the same order.
        let mut writes = writes.to_vec();
        writes.sort_by(|a, b| a.record.id.cmp(&b.record.id));
        let blobs: BTreeMap<BlobId, &Blob> = writes
            .iter()
            .flat_map(|write| write.bodies)
            .flat_map(|body| body.blobs().iter().map(|(id, blob)| (*id, blob)))
            .collect();
        let mut uploaded = BTreeMap::new();
        loop {
            self.upload(&blobs, &mut uploaded, now_ms).await?;
            // Another writer or the collector may have changed what is stored.
            if self.commit(&writes, &blobs, &mut uploaded).await? {
                return Ok(());
            }
        }
    }

    /// Store media that no blob holds yet. The object is registered as garbage
    /// until the transaction that refers to it commits.
    async fn upload(
        &self,
        blobs: &BTreeMap<BlobId, &Blob>,
        uploaded: &mut BTreeMap<BlobId, String>,
        now_ms: i64,
    ) -> Result<()> {
        let media: Vec<_> = blobs
            .iter()
            .filter_map(|(id, blob)| match &blob.data {
                BlobData::Media(bytes) if !uploaded.contains_key(id) => Some((*id, bytes)),
                _ => None,
            })
            .collect();
        let stored = stored(&self.store.db, media.iter().map(|(id, _)| *id)).await?;
        for (id, bytes) in media {
            if stored.contains(&id) {
                continue;
            }
            // Names are never reused, so deleting an old object is always safe.
            let nonce = getrandom::u64().map_err(|_| Error::ObjectName)?;
            let name = format!("logs/{id}-{nonce:016x}");
            let row = garbage::Model {
                object: name.clone(),
                delete_after_ms: now_ms.saturating_add(UPLOAD_MS),
                claimed: false,
            };
            if !insert_new(&self.store.db, row).await? {
                return Err(Error::Conflict);
            }
            self.objects
                .write(&name, bytes.clone())
                .await
                .map_err(object)?;
            uploaded.insert(id, name);
        }
        Ok(())
    }

    /// Returns false, with nothing written, if media has to be uploaded again.
    async fn commit(
        &self,
        writes: &[LogWrite<'_>],
        blobs: &BTreeMap<BlobId, &Blob>,
        uploaded: &mut BTreeMap<BlobId, String>,
    ) -> Result<bool> {
        let tx = self.begin(false).await?;
        for write in writes {
            save_record(&tx, write.record).await?;
        }

        let stored = stored(&tx, blobs.keys().copied()).await?;
        // In the order of their IDs, so concurrent writers cannot deadlock.
        let missing: Vec<_> = blobs
            .iter()
            .filter(|(id, _)| !stored.contains(id))
            .map(|(id, blob)| (*id, *blob))
            .collect();
        for (id, blob) in &missing {
            if matches!(blob.data, BlobData::Media(_)) {
                let Some(name) = uploaded.get(id) else {
                    return Ok(false);
                };
                if !insert_media(&tx, *id, blob.raw_size, name).await? {
                    uploaded.remove(id);
                    return Ok(false);
                }
            }
        }
        for batch in missing.chunks(BATCH) {
            let rows: Vec<_> = batch
                .iter()
                .filter_map(|(id, blob)| match &blob.data {
                    BlobData::Inline { encoding, bytes } => Some(blob::Model {
                        id: id.0.to_vec(),
                        compressed: *encoding == Encoding::Zstd,
                        raw_size: Some(blob.raw_size as i64),
                        data: Some(bytes.clone()),
                        object: None,
                    }),
                    BlobData::Media(_) => None,
                })
                .collect();
            insert_all::<blob::Entity>(&tx, rows).await?;
        }
        let refs = missing.iter().flat_map(|(parent, blob)| {
            blob.children.iter().map(|child| blob_ref::Model {
                parent_id: parent.0.to_vec(),
                child_id: child.0.to_vec(),
            })
        });
        insert_all::<blob_ref::Entity>(&tx, refs.collect()).await?;

        let mut segments = Vec::new();
        let mut links = BTreeSet::new();
        for write in writes {
            let id = write.record.id.as_str();
            for body in write.bodies {
                if body.segment == 0 {
                    save_body(&tx, id, body).await?;
                } else {
                    segments.push(segment::Model {
                        record_id: id.to_owned(),
                        direction: to_name(body.info.direction)?,
                        turn: body.info.turn as i64,
                        segment: body.segment as i64,
                        state: to_name(body.info.state)?,
                        size: body.info.size as i64,
                        root_id: body.root().map(|id| id.0.to_vec()),
                    });
                }
            }
            for other in write.links {
                links.insert(match write.record.side {
                    Side::Downstream => (id, other.as_str()),
                    Side::Upstream => (other.as_str(), id),
                });
            }
        }
        insert_all::<segment::Entity>(&tx, segments).await?;
        let links: Vec<_> = links
            .into_iter()
            .map(|(downstream_id, upstream_id)| link::Model {
                downstream_id: downstream_id.to_owned(),
                upstream_id: upstream_id.to_owned(),
            })
            .collect();
        insert_all::<link::Entity>(&tx, links).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }

    /// Fill the filter columns of records that were written before the columns
    /// existed. Call it once after such a database was synchronized. Until then
    /// the filters of [`LogQuery`](super::LogQuery) miss these records.
    pub async fn index_records(&self) -> Result<u64> {
        let tx = self.begin(true).await?;
        let postgres = tx.get_database_backend() == DbBackend::Postgres;
        let field = |path: &str| {
            if postgres {
                format!("CAST(data AS json) #>> '{{{}}}'", path.replace('.', ","))
            } else {
                format!("json_extract(data, '$.{path}')")
            }
        };
        let sql = format!(
            "UPDATE gpmux_log_records SET operation = {}, model = {}, provider = {},
                credential_id = {}, outcome = {}, status = CAST(COALESCE({}, {}) AS INTEGER)
            WHERE outcome IS NULL",
            field("operation"),
            field("model"),
            field("provider"),
            field("credential_id"),
            field("outcome"),
            field("exchange.status"),
            field("exchange.handshake.status"),
        );
        let updated = execute(&tx, &sql, Vec::new()).await?;
        tx.commit().await.map_err(database)?;
        Ok(updated)
    }
}

async fn save_record(tx: &impl ConnectionTrait, record: &Record) -> Result<()> {
    let connection_id = match &record.exchange {
        Exchange::Turn { connection_id, .. } => Some(connection_id.clone()),
        _ => None,
    };
    let status = match &record.exchange {
        Exchange::Http(http)
        | Exchange::WebSocket {
            handshake: http, ..
        } => http.status,
        Exchange::Turn { .. } => None,
    };
    let values = vec![
        record.id.clone().into(),
        to_name(record.side)?.into(),
        record.identity.user_id.clone().into(),
        record.identity.key_id.clone().into(),
        connection_id.into(),
        record.started_at_ms.into(),
        record.ended_at_ms.into(),
        record.operation.clone().into(),
        record.model.clone().into(),
        record.provider.clone().into(),
        record.credential_id.clone().into(),
        to_name(record.outcome)?.into(),
        status.map(i32::from).into(),
        serde_json::to_string(record)?.into(),
        record.identity.organization_id.clone().into(),
        record.identity.grant_id.clone().into(),
    ];
    if execute(tx, SAVE_RECORD, values).await? == 0 {
        return Err(Error::Conflict);
    }
    Ok(())
}

async fn save_body(tx: &impl ConnectionTrait, record_id: &str, body: &EncodedBody) -> Result<()> {
    let row = body::Model {
        record_id: record_id.to_owned(),
        direction: to_name(body.info.direction)?,
        turn: body.info.turn as i64,
        state: to_name(body.info.state)?,
        size: body.info.size as i64,
        root_id: body.root().map(|id| id.0.to_vec()),
    };
    body::Entity::insert(row.into_active_model())
        .on_conflict(
            OnConflict::columns([
                body::Column::RecordId,
                body::Column::Direction,
                body::Column::Turn,
            ])
            .update_columns([
                body::Column::State,
                body::Column::Size,
                body::Column::RootId,
            ])
            // A late repetition does not bring pruned content back.
            .action_and_where(body::Column::State.ne("pruned"))
            .to_owned(),
        )
        .exec_without_returning(tx)
        .await
        .map_err(database)?;
    Ok(())
}

/// Returns false if the upload took so long that its object was given up.
async fn insert_media(
    tx: &impl ConnectionTrait,
    id: BlobId,
    size: u64,
    name: &str,
) -> Result<bool> {
    let row = blob::Model {
        id: id.0.to_vec(),
        compressed: false,
        raw_size: Some(size as i64),
        data: None,
        object: Some(name.to_owned()),
    };
    if !insert_new(tx, row).await? {
        // Another writer was faster. Our object stays registered as garbage.
        return Ok(true);
    }
    let released = garbage::Entity::delete_many()
        .filter(garbage::Column::Object.eq(name))
        .filter(garbage::Column::Claimed.eq(false))
        .exec(tx)
        .await
        .map_err(database)?;
    Ok(released.rows_affected == 1)
}

/// Insert rows, skipping those that exist.
pub(super) async fn insert_all<E>(tx: &impl ConnectionTrait, rows: Vec<E::Model>) -> Result<()>
where
    E: EntityTrait,
    E::Model: IntoActiveModel<E::ActiveModel>,
{
    let mut rows = rows.into_iter().map(IntoActiveModel::into_active_model);
    loop {
        let batch: Vec<E::ActiveModel> = rows.by_ref().take(BATCH).collect();
        if batch.is_empty() {
            return Ok(());
        }
        E::insert_many(batch)
            .on_conflict_do_nothing()
            .exec_without_returning(tx)
            .await
            .map_err(database)?;
    }
}

async fn stored(
    db: &impl ConnectionTrait,
    ids: impl Iterator<Item = BlobId>,
) -> Result<BTreeSet<BlobId>> {
    let ids: Vec<_> = ids.map(|id| id.0.to_vec()).collect();
    let mut stored = BTreeSet::new();
    for batch in ids.chunks(BATCH) {
        let found: Vec<Vec<u8>> = blob::Entity::find()
            .select_only()
            .column(blob::Column::Id)
            .filter(blob::Column::Id.is_in(batch.iter().cloned()))
            .into_tuple()
            .all(db)
            .await
            .map_err(database)?;
        for id in found {
            stored.insert(blob_id(id)?);
        }
    }
    Ok(stored)
}

pub(super) fn blob_id(bytes: Vec<u8>) -> Result<BlobId> {
    let id = bytes
        .try_into()
        .map_err(|_| Error::Database("malformed blob ID".into()))?;
    Ok(BlobId(id))
}
