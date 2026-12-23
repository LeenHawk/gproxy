use super::{
    LogStore,
    entity::{body, link, record},
    from_name, object, to_name,
    write::blob_id,
};
use crate::{Result, database};
use gpmux_file::Buffer;
use gpmux_observability::{
    BlobId, Body, BodyInfo, Direction, Encoding, Record, Side, decode, decompress,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    Statement,
};
use std::collections::HashMap;

// Authorize and traverse the references in one database snapshot.
const AUTHORIZED: &str = "
WITH RECURSIVE visible(id) AS (
    SELECT id FROM gpmux_log_records WHERE id = $1
      AND ($2 = 'admin' OR (side = 'downstream' AND
          (($2 = 'user' AND user_id = $3) OR ($2 = 'key' AND key_id = $3))))
), ";

const BODY_BLOBS: &str = "
reachable (root, id) AS (
    SELECT root_id, root_id FROM gpmux_log_bodies
    WHERE record_id IN (SELECT id FROM visible) AND direction = $4 AND turn = $5 AND root_id IS NOT NULL
    UNION
    SELECT reachable.root, r.child_id
    FROM gpmux_log_blob_refs r JOIN reachable ON r.parent_id = reachable.id
)
SELECT reachable.root AS root, b.id AS id, b.compressed AS compressed, b.data AS data,
    b.object AS object
FROM reachable JOIN gpmux_log_blobs b ON b.id = reachable.id";

/// Finds an object only through a body of the given record.
const MEDIA_OBJECT: &str = "
reachable (id) AS (
    SELECT root_id FROM gpmux_log_bodies WHERE record_id IN (SELECT id FROM visible) AND root_id IS NOT NULL
    UNION
    SELECT r.child_id
    FROM gpmux_log_blob_refs r JOIN reachable ON r.parent_id = reachable.id
)
SELECT b.object AS object
FROM reachable JOIN gpmux_log_blobs b ON b.id = reachable.id
WHERE b.id = $4 AND b.object IS NOT NULL";

/// Whose records a request may see. Everything else is reported as missing.
#[derive(Debug, Clone, Copy)]
pub enum LogAccess<'a> {
    /// All records on both sides.
    Admin,
    /// Downstream records of a user. Upstream records show how the gateway
    /// serves a request and stay with administrators.
    User(&'a str),
    /// Downstream records of an API key.
    Key(&'a str),
}

impl<'a> LogAccess<'a> {
    fn binding(self) -> (&'static str, &'a str) {
        match self {
            Self::Admin => ("admin", ""),
            Self::User(id) => ("user", id),
            Self::Key(id) => ("key", id),
        }
    }

    fn condition(self) -> Condition {
        let owner = match self {
            Self::Admin => return Condition::all(),
            Self::User(id) => record::Column::UserId.eq(id),
            Self::Key(id) => record::Column::KeyId.eq(id),
        };
        Condition::all()
            .add(owner)
            .add(record::Column::Side.eq("downstream"))
    }
}

/// Filters are combined. Records are returned newest first.
#[derive(Debug, Clone, Copy)]
pub struct LogQuery<'a> {
    pub side: Option<Side>,
    pub user_id: Option<&'a str>,
    pub key_id: Option<&'a str>,
    /// Only the turns of this connection.
    pub connection_id: Option<&'a str>,
    /// `started_at_ms` and `id` of the last record of the previous page.
    pub before: Option<(i64, &'a str)>,
    pub limit: u64,
}

impl Default for LogQuery<'_> {
    fn default() -> Self {
        Self {
            side: None,
            user_id: None,
            key_id: None,
            connection_id: None,
            before: None,
            limit: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    pub record: Record,
    pub bodies: Vec<BodyInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogDetail {
    pub record: Record,
    pub bodies: Vec<BodyInfo>,
    /// Records on the other side, for administrators. Some may not exist.
    pub links: Vec<String>,
}

impl LogStore {
    /// List metadata without reading any body.
    pub async fn records(
        &self,
        access: LogAccess<'_>,
        query: LogQuery<'_>,
    ) -> Result<Vec<LogEntry>> {
        let mut condition = access.condition();
        if let Some(side) = query.side {
            condition = condition.add(record::Column::Side.eq(to_name(side)?));
        }
        for (column, value) in [
            (record::Column::UserId, query.user_id),
            (record::Column::KeyId, query.key_id),
            (record::Column::ConnectionId, query.connection_id),
        ] {
            if let Some(value) = value {
                condition = condition.add(column.eq(value));
            }
        }
        if let Some((started_at_ms, id)) = query.before {
            let time = record::Column::StartedAtMs;
            condition = condition.add(
                Condition::any().add(time.lt(started_at_ms)).add(
                    Condition::all()
                        .add(time.eq(started_at_ms))
                        .add(record::Column::Id.lt(id)),
                ),
            );
        }
        let rows = record::Entity::find()
            .filter(condition)
            .order_by_desc(record::Column::StartedAtMs)
            .order_by_desc(record::Column::Id)
            .limit(query.limit)
            .all(&self.store.db)
            .await
            .map_err(database)?;
        let ids = rows.iter().map(|row| row.id.clone()).collect();
        let mut bodies = self.body_info(ids).await?;
        rows.into_iter()
            .map(|row| {
                Ok(LogEntry {
                    record: serde_json::from_str(&row.data)?,
                    bodies: bodies.remove(&row.id).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Read one record with its links, still without the content of its bodies.
    pub async fn record(&self, access: LogAccess<'_>, id: &str) -> Result<Option<LogDetail>> {
        let Some(row) = self.visible(access, id).await? else {
            return Ok(None);
        };
        let links = if matches!(access, LogAccess::Admin) {
            link::Entity::find()
                .filter(
                    Condition::any()
                        .add(link::Column::DownstreamId.eq(id))
                        .add(link::Column::UpstreamId.eq(id)),
                )
                .all(&self.store.db)
                .await
                .map_err(database)?
        } else {
            Vec::new()
        };
        Ok(Some(LogDetail {
            record: serde_json::from_str(&row.data)?,
            bodies: self
                .body_info(vec![row.id])
                .await?
                .remove(id)
                .unwrap_or_default(),
            links: links
                .into_iter()
                .map(|link| {
                    if link.downstream_id == id {
                        link.upstream_id
                    } else {
                        link.downstream_id
                    }
                })
                .collect(),
        }))
    }

    /// Rebuild one body. None if there is no content, see [`BodyInfo::state`].
    /// With `inline_media`, media is read as well and written into the JSON.
    pub async fn body(
        &self,
        access: LogAccess<'_>,
        id: &str,
        direction: Direction,
        turn: u64,
        inline_media: bool,
    ) -> Result<Option<Body>> {
        let (kind, owner) = access.binding();
        let rows = self
            .store
            .db
            .query_all_raw(Statement::from_sql_and_values(
                self.store.db.get_database_backend(),
                format!("{AUTHORIZED}{BODY_BLOBS}"),
                [
                    id.into(),
                    kind.into(),
                    owner.into(),
                    to_name(direction)?.into(),
                    (turn as i64).into(),
                ],
            ))
            .await
            .map_err(database)?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let root = blob_id(first.try_get("", "root").map_err(database)?)?;
        let mut blobs = HashMap::with_capacity(rows.len());
        for row in &rows {
            let id = blob_id(row.try_get("", "id").map_err(database)?)?;
            let data: Option<Vec<u8>> = row.try_get("", "data").map_err(database)?;
            let name: Option<String> = row.try_get("", "object").map_err(database)?;
            if let Some(data) = data {
                let compressed: bool = row.try_get("", "compressed").map_err(database)?;
                let encoding = if compressed {
                    Encoding::Zstd
                } else {
                    Encoding::Raw
                };
                blobs.insert(id, decompress(encoding, data)?);
            } else if let Some(name) = name
                && inline_media
            {
                let bytes = self.objects.read(&name).await.map_err(object)?;
                blobs.insert(id, bytes.to_vec());
            }
        }
        Ok(Some(decode(root, &blobs)?))
    }

    /// Read the bytes of one media item listed in [`Body::media`].
    pub async fn media(
        &self,
        access: LogAccess<'_>,
        id: &str,
        media: BlobId,
    ) -> Result<Option<Buffer>> {
        let (kind, owner) = access.binding();
        let row = self
            .store
            .db
            .query_one_raw(Statement::from_sql_and_values(
                self.store.db.get_database_backend(),
                format!("{AUTHORIZED}{MEDIA_OBJECT}"),
                [
                    id.into(),
                    kind.into(),
                    owner.into(),
                    media.0.to_vec().into(),
                ],
            ))
            .await
            .map_err(database)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let name: String = row.try_get("", "object").map_err(database)?;
        Ok(Some(self.objects.read(&name).await.map_err(object)?))
    }

    async fn visible(&self, access: LogAccess<'_>, id: &str) -> Result<Option<record::Model>> {
        record::Entity::find_by_id(id)
            .filter(access.condition())
            .one(&self.store.db)
            .await
            .map_err(database)
    }

    async fn body_info(&self, ids: Vec<String>) -> Result<HashMap<String, Vec<BodyInfo>>> {
        let rows = body::Entity::find()
            .filter(body::Column::RecordId.is_in(ids))
            .order_by_asc(body::Column::Turn)
            .order_by_asc(body::Column::Direction)
            .all(&self.store.db)
            .await
            .map_err(database)?;
        let mut bodies: HashMap<_, Vec<_>> = HashMap::new();
        for row in rows {
            bodies.entry(row.record_id).or_default().push(BodyInfo {
                direction: from_name(row.direction)?,
                turn: row.turn as u64,
                state: from_name(row.state)?,
                size: row.size as u64,
            });
        }
        Ok(bodies)
    }
}
