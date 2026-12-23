use super::{
    LogStore,
    entity::{blob, blob_ref, body, garbage, link},
    object, to_name,
};
use crate::{Error, Result, database, insert_new};
use gpmux_observability::{Blob, BlobData, BlobId, EncodedBody, Encoding, Exchange, Record, Side};
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, QuerySelect,
    Statement, sea_query::OnConflict,
};
use std::collections::{BTreeMap, BTreeSet};

/// An ended record is final: a late write of its start changes nothing.
const SAVE_RECORD: &str = "
INSERT INTO gpmux_log_records
    (id, side, user_id, key_id, connection_id, started_at_ms, ended_at_ms, data)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
ON CONFLICT (id) DO UPDATE SET
    ended_at_ms = excluded.ended_at_ms,
    data = excluded.data
WHERE gpmux_log_records.side = excluded.side
    AND gpmux_log_records.user_id IS NOT DISTINCT FROM excluded.user_id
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
    /// ends; links and bodies of earlier calls stay.
    ///
    /// Media is uploaded first. If the call fails, `delete_objects` removes the
    /// uploads an hour later.
    pub async fn save(&self, write: LogWrite<'_>, now_ms: i64) -> Result<()> {
        let scope = write.record.scope();
        if write.bodies.iter().any(|b| b.scope() != &scope) {
            return Err(Error::Conflict);
        }
        let blobs: BTreeMap<BlobId, &Blob> = write
            .bodies
            .iter()
            .flat_map(|body| body.blobs().iter().map(|(id, blob)| (*id, blob)))
            .collect();
        let mut uploaded = BTreeMap::new();
        loop {
            self.upload(&blobs, &mut uploaded, now_ms).await?;
            // Another writer or the collector may have changed what is stored.
            if self.commit(write, &blobs, &mut uploaded).await? {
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
        write: LogWrite<'_>,
        blobs: &BTreeMap<BlobId, &Blob>,
        uploaded: &mut BTreeMap<BlobId, String>,
    ) -> Result<bool> {
        let tx = self.begin(false).await?;
        save_record(&tx, write.record).await?;

        let stored = stored(&tx, blobs.keys().copied()).await?;
        // In the order of their IDs, so concurrent writers cannot deadlock.
        let missing: Vec<_> = blobs
            .iter()
            .filter(|(id, _)| !stored.contains(id))
            .map(|(id, blob)| (*id, *blob))
            .collect();
        let mut inline = Vec::new();
        for (id, blob) in &missing {
            let (encoding, bytes) = match &blob.data {
                BlobData::Inline { encoding, bytes } => (*encoding, bytes),
                BlobData::Media(_) => {
                    let Some(name) = uploaded.get(id) else {
                        return Ok(false);
                    };
                    if !insert_media(&tx, *id, name).await? {
                        uploaded.remove(id);
                        return Ok(false);
                    }
                    continue;
                }
            };
            inline.push(blob::Model {
                id: id.0.to_vec(),
                compressed: encoding == Encoding::Zstd,
                data: Some(bytes.clone()),
                object: None,
            });
        }
        insert_all::<blob::Entity>(&tx, inline).await?;
        let refs = missing.iter().flat_map(|(parent, blob)| {
            blob.children.iter().map(|child| blob_ref::Model {
                parent_id: parent.0.to_vec(),
                child_id: child.0.to_vec(),
            })
        });
        insert_all::<blob_ref::Entity>(&tx, refs.collect()).await?;

        for encoded in write.bodies {
            save_body(&tx, &write.record.id, encoded).await?;
        }
        let links = write.links.iter().map(|other| {
            let (downstream_id, upstream_id) = match write.record.side {
                Side::Downstream => (&write.record.id, other),
                Side::Upstream => (other, &write.record.id),
            };
            link::Model {
                downstream_id: downstream_id.clone(),
                upstream_id: upstream_id.clone(),
            }
        });
        insert_all::<link::Entity>(&tx, links.collect()).await?;
        tx.commit().await.map_err(database)?;
        Ok(true)
    }
}

async fn save_record(tx: &impl ConnectionTrait, record: &Record) -> Result<()> {
    let connection_id = match &record.exchange {
        Exchange::Turn { connection_id, .. } => Some(connection_id.clone()),
        _ => None,
    };
    let result = tx
        .execute_raw(Statement::from_sql_and_values(
            tx.get_database_backend(),
            SAVE_RECORD,
            [
                record.id.clone().into(),
                to_name(record.side)?.into(),
                record.identity.user_id.clone().into(),
                record.identity.key_id.clone().into(),
                connection_id.into(),
                record.started_at_ms.into(),
                record.ended_at_ms.into(),
                serde_json::to_string(record)?.into(),
            ],
        ))
        .await
        .map_err(database)?;
    if result.rows_affected() == 0 {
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
            .to_owned(),
        )
        .exec_without_returning(tx)
        .await
        .map_err(database)?;
    Ok(())
}

/// Returns false if the upload took so long that its object was given up.
async fn insert_media(tx: &impl ConnectionTrait, id: BlobId, name: &str) -> Result<bool> {
    let row = blob::Model {
        id: id.0.to_vec(),
        compressed: false,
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
async fn insert_all<E>(tx: &impl ConnectionTrait, rows: Vec<E::Model>) -> Result<()>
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
