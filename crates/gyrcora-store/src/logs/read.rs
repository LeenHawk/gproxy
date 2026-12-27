use super::{
    LogStore,
    entity::{link, record},
    from_name, object, placeholders, query, to_name, unsigned,
    write::blob_id,
};
use crate::{Result, database};
use gyrcora_file::Buffer;
use gyrcora_observability::{
    BlobId, Body, BodyInfo, Content, Direction, Encoding, MediaAt, Outcome, Record, Side, decode,
    decompress,
};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{BinOper, Expr},
};
use std::collections::{BTreeMap, HashMap};

// Authorize and traverse the references in one database snapshot.
const AUTHORIZED: &str = "
WITH RECURSIVE visible(id) AS (
    SELECT id FROM gyrcora_log_records WHERE id = $1
      AND ($2 = 'admin' OR (side = 'downstream' AND
          (($2 = 'user' AND user_id = $3 AND organization_id IS NULL)
           OR ($2 = 'member' AND user_id = $3 AND organization_id = $4)
           OR ($2 = 'grant' AND grant_id = $3)
           OR ($2 = 'key' AND key_id = $3 AND grant_id IS NULL))))
), ";

/// Each blob once. `segment` is set for the root of a segment.
const BODY_BLOBS: &str = "
roots (segment, id) AS (
    SELECT 0, root_id FROM gyrcora_log_bodies
    WHERE record_id IN (SELECT id FROM visible) AND direction = $5 AND turn = $6 AND root_id IS NOT NULL
    UNION ALL
    SELECT segment, root_id FROM gyrcora_log_segments
    WHERE record_id IN (SELECT id FROM visible) AND direction = $5 AND turn = $6 AND root_id IS NOT NULL
), reachable (id) AS (
    SELECT id FROM roots
    UNION
    SELECT r.child_id
    FROM gyrcora_log_blob_refs r JOIN reachable ON r.parent_id = reachable.id
)
SELECT roots.segment AS segment, b.id AS id, b.compressed AS compressed, b.data AS data,
    b.object AS object
FROM reachable JOIN gyrcora_log_blobs b ON b.id = reachable.id
    LEFT JOIN roots ON roots.id = b.id";

/// Finds an object only through a body of the given record.
const MEDIA_OBJECT: &str = "
reachable (id) AS (
    SELECT root_id FROM gyrcora_log_bodies WHERE record_id IN (SELECT id FROM visible) AND root_id IS NOT NULL
    UNION
    SELECT root_id FROM gyrcora_log_segments WHERE record_id IN (SELECT id FROM visible) AND root_id IS NOT NULL
    UNION
    SELECT r.child_id
    FROM gyrcora_log_blob_refs r JOIN reachable ON r.parent_id = reachable.id
)
SELECT b.object AS object
FROM reachable JOIN gyrcora_log_blobs b ON b.id = reachable.id
WHERE b.id = $5 AND b.object IS NOT NULL";

/// Whose records a request may see. Everything else is reported as missing.
#[derive(Debug, Clone, Copy)]
pub enum LogAccess<'a> {
    /// All records on both sides.
    Admin,
    /// Personal downstream records of a user. Upstream records show how the gateway
    /// serves a request and stay with administrators.
    User(&'a str),
    Member {
        user: &'a str,
        organization: &'a str,
    },
    Grant(&'a str),
    /// Downstream records of an API key.
    Key(&'a str),
}

impl<'a> From<&'a gyrcora_billing::Identity> for LogAccess<'a> {
    fn from(identity: &'a gyrcora_billing::Identity) -> Self {
        use gyrcora_billing::Access;
        match &identity.access {
            Access::Grant { id, .. } => Self::Grant(id),
            Access::Key(id) => Self::Key(id),
            Access::Session => match &identity.organization_id {
                Some(organization) => Self::Member {
                    user: &identity.user_id,
                    organization,
                },
                None => Self::User(&identity.user_id),
            },
        }
    }
}

impl<'a> LogAccess<'a> {
    fn binding(self) -> (&'static str, &'a str, &'a str) {
        match self {
            Self::Admin => ("admin", "", ""),
            Self::User(id) => ("user", id, ""),
            Self::Member { user, organization } => ("member", user, organization),
            Self::Grant(id) => ("grant", id, ""),
            Self::Key(id) => ("key", id, ""),
        }
    }

    fn condition(self) -> Condition {
        let owner = match self {
            Self::Admin => return Condition::all(),
            Self::User(id) => Condition::all()
                .add(record::Column::UserId.eq(id))
                .add(record::Column::OrganizationId.is_null()),
            Self::Member { user, organization } => Condition::all()
                .add(record::Column::UserId.eq(user))
                .add(record::Column::OrganizationId.eq(organization)),
            Self::Grant(id) => Condition::all().add(record::Column::GrantId.eq(id)),
            Self::Key(id) => Condition::all()
                .add(record::Column::KeyId.eq(id))
                .add(record::Column::GrantId.is_null()),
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
    pub operation: Option<&'a str>,
    pub model: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub credential_id: Option<&'a str>,
    pub outcome: Option<Outcome>,
    /// Status of the response or the WebSocket handshake.
    pub status: Option<u16>,
    /// Started at or after this time.
    pub from_ms: Option<i64>,
    /// Started before this time.
    pub until_ms: Option<i64>,
    /// Only ended records, inclusive.
    pub min_duration_ms: Option<u64>,
    /// Only ended records, inclusive.
    pub max_duration_ms: Option<u64>,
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
            operation: None,
            model: None,
            provider: None,
            credential_id: None,
            outcome: None,
            status: None,
            from_ms: None,
            until_ms: None,
            min_duration_ms: None,
            max_duration_ms: None,
            before: None,
            limit: 100,
        }
    }
}

impl LogQuery<'_> {
    pub(super) fn condition(&self) -> Result<Condition> {
        let mut condition = Condition::all();
        if let Some(side) = self.side {
            condition = condition.add(record::Column::Side.eq(to_name(side)?));
        }
        for (column, value) in [
            (record::Column::UserId, self.user_id),
            (record::Column::KeyId, self.key_id),
            (record::Column::ConnectionId, self.connection_id),
            (record::Column::Operation, self.operation),
            (record::Column::Model, self.model),
            (record::Column::Provider, self.provider),
            (record::Column::CredentialId, self.credential_id),
        ] {
            if let Some(value) = value {
                condition = condition.add(column.eq(value));
            }
        }
        if let Some(outcome) = self.outcome {
            condition = condition.add(record::Column::Outcome.eq(to_name(outcome)?));
        }
        if let Some(status) = self.status {
            condition = condition.add(record::Column::Status.eq(i32::from(status)));
        }
        let time = record::Column::StartedAtMs;
        if let Some(from_ms) = self.from_ms {
            condition = condition.add(time.gte(from_ms));
        }
        if let Some(until_ms) = self.until_ms {
            condition = condition.add(time.lt(until_ms));
        }
        if let Some(min) = self.min_duration_ms {
            condition = condition.add(duration(BinOper::GreaterThanOrEqual, min));
        }
        if let Some(max) = self.max_duration_ms {
            condition = condition.add(duration(BinOper::SmallerThanOrEqual, max));
        }
        if let Some((started_at_ms, id)) = self.before {
            condition = condition.add(
                Condition::any().add(time.lt(started_at_ms)).add(
                    Condition::all()
                        .add(time.eq(started_at_ms))
                        .add(record::Column::Id.lt(id)),
                ),
            );
        }
        Ok(condition)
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
        let rows = record::Entity::find()
            .filter(access.condition().add(query.condition()?))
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

    /// Rebuild one body from all its segments. None if there is no content, see
    /// [`BodyInfo::state`], which also tells whether a segment is missing.
    /// With `inline_media`, media is read as well and written into the JSON.
    pub async fn body(
        &self,
        access: LogAccess<'_>,
        id: &str,
        direction: Direction,
        turn: u64,
        inline_media: bool,
    ) -> Result<Option<Body>> {
        let (kind, owner, organization) = access.binding();
        let rows = query(
            &self.store.db,
            &format!("{AUTHORIZED}{BODY_BLOBS}"),
            vec![
                id.into(),
                kind.into(),
                owner.into(),
                organization.into(),
                to_name(direction)?.into(),
                (turn as i64).into(),
            ],
        )
        .await?;
        let mut roots = BTreeMap::new();
        let mut blobs = HashMap::with_capacity(rows.len());
        for row in &rows {
            let id = blob_id(row.try_get("", "id").map_err(database)?)?;
            let segment: Option<i64> = row.try_get("", "segment").map_err(database)?;
            if let Some(segment) = segment {
                roots.insert(segment, id);
            }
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
        let mut segments = roots.into_values().map(|root| decode(root, &blobs));
        let Some(first) = segments.next() else {
            return Ok(None);
        };
        let mut body = first?;
        for segment in segments {
            append(&mut body, segment?)?;
        }
        Ok(Some(body))
    }

    /// Read the bytes of one media item listed in [`Body::media`].
    pub async fn media(
        &self,
        access: LogAccess<'_>,
        id: &str,
        media: BlobId,
    ) -> Result<Option<Buffer>> {
        let (kind, owner, organization) = access.binding();
        let rows = query(
            &self.store.db,
            &format!("{AUTHORIZED}{MEDIA_OBJECT}"),
            vec![
                id.into(),
                kind.into(),
                owner.into(),
                organization.into(),
                media.0.to_vec().into(),
            ],
        )
        .await?;
        let Some(row) = rows.first() else {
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

    /// Combine the segments of each body. Content that is only known in part,
    /// because segments differ in state or one is missing, is partial.
    async fn body_info(&self, ids: Vec<String>) -> Result<HashMap<String, Vec<BodyInfo>>> {
        let mut bodies: HashMap<_, Vec<_>> = HashMap::new();
        if ids.is_empty() {
            return Ok(bodies);
        }
        let list = placeholders(ids.len());
        let sql = format!(
            "SELECT record_id, direction, turn, CAST(SUM(size) AS BIGINT) AS size,
                CASE WHEN MAX(CASE state WHEN 'pruned' THEN 1 ELSE 0 END) = 1 THEN 'pruned'
                    WHEN COUNT(*) <= MAX(segment) OR MIN(state) <> MAX(state) THEN 'partial'
                    ELSE MIN(state) END AS state
            FROM (
                SELECT record_id, direction, turn, 0 AS segment, state, size
                FROM gyrcora_log_bodies WHERE record_id IN ({list})
                UNION ALL
                SELECT record_id, direction, turn, segment, state, size
                FROM gyrcora_log_segments WHERE record_id IN ({list})
            ) parts
            GROUP BY record_id, direction, turn
            ORDER BY turn, direction"
        );
        let ids = ids.into_iter().map(Into::into).collect();
        for row in query(&self.store.db, &sql, ids).await? {
            let record_id: String = row.try_get("", "record_id").map_err(database)?;
            bodies.entry(record_id).or_default().push(BodyInfo {
                direction: from_name(row.try_get("", "direction").map_err(database)?)?,
                turn: unsigned(&row, "turn")?,
                state: from_name(row.try_get("", "state").map_err(database)?)?,
                size: unsigned(&row, "size")?,
            });
        }
        Ok(bodies)
    }
}

fn duration(compare: BinOper, ms: u64) -> Expr {
    // Implemented for columns as well, where it hides the methods of SeaORM.
    use sea_orm::sea_query::ExprTrait;

    let limit = i64::try_from(ms).unwrap_or(i64::MAX);
    Expr::cust("ended_at_ms - started_at_ms").binary(compare, limit)
}

/// Only events are saved in segments.
fn append(body: &mut Body, next: Body) -> Result<()> {
    let (Content::Events(events), Content::Events(more)) = (&mut body.content, next.content) else {
        return Err(gyrcora_observability::Error::InvalidManifest.into());
    };
    let offset = events.len();
    events.extend(more);
    body.media.extend(next.media.into_iter().map(|at| MediaAt {
        entry: at.entry + offset,
        ..at
    }));
    Ok(())
}
