use super::{
    LogQuery, LogStore,
    cleanup::PRUNE_LINKS,
    entity::{link, record},
    execute,
};
use crate::{Result, database};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QuerySelect, QueryTrait};

const BATCH: usize = 500;

/// Which records to delete on request.
#[derive(Debug, Clone, Copy)]
pub enum LogSelection<'a> {
    Ids(&'a [String]),
    /// The limit is ignored.
    Query(LogQuery<'a>),
}

impl LogStore {
    /// Delete finished records with their content. The turns of a connection
    /// and the upstream exchanges of a client request go with them. Usage and
    /// billing are kept. Returns how many selected records were deleted.
    pub async fn delete_records(&self, selection: LogSelection<'_>, now_ms: i64) -> Result<u64> {
        let mut total = 0;
        match selection {
            LogSelection::Ids(ids) => {
                for ids in ids.chunks(BATCH) {
                    let chosen = record::Column::Id.is_in(ids);
                    total += self.delete_batch(Condition::all().add(chosen)).await?;
                }
            }
            LogSelection::Query(query) => {
                let condition = query.condition()?;
                loop {
                    let deleted = self.delete_batch(condition.clone()).await?;
                    if deleted == 0 {
                        break;
                    }
                    total += deleted;
                }
            }
        }
        execute(&self.store.db, PRUNE_LINKS, Vec::new()).await?;
        self.collect_blobs(now_ms).await?;
        self.delete_objects(now_ms).await?;
        Ok(total)
    }

    async fn delete_batch(&self, condition: Condition) -> Result<u64> {
        let tx = self.begin(true).await?;
        let open = record::Entity::find()
            .select_only()
            .column(record::Column::Id)
            .filter(record::Column::EndedAtMs.is_null())
            .into_query();
        let closed = Condition::all()
            .add(record::Column::EndedAtMs.is_not_null())
            .add(
                Condition::any()
                    .add(record::Column::ConnectionId.is_null())
                    .add(record::Column::ConnectionId.not_in_subquery(open)),
            );
        let ids: Vec<String> = record::Entity::find()
            .select_only()
            .column(record::Column::Id)
            .filter(condition)
            .filter(closed.clone())
            .limit(BATCH as u64)
            .into_tuple()
            .all(&tx)
            .await
            .map_err(database)?;
        if ids.is_empty() {
            return Ok(0);
        }
        let turns: Vec<String> = record::Entity::find()
            .select_only()
            .column(record::Column::Id)
            .filter(record::Column::ConnectionId.is_in(&ids))
            .into_tuple()
            .all(&tx)
            .await
            .map_err(database)?;
        let mut upstream = Vec::new();
        for ids in [&ids, &turns] {
            for ids in ids.chunks(BATCH) {
                let linked: Vec<String> = link::Entity::find()
                    .select_only()
                    .column(link::Column::UpstreamId)
                    .filter(link::Column::DownstreamId.is_in(ids))
                    .into_tuple()
                    .all(&tx)
                    .await
                    .map_err(database)?;
                upstream.extend(linked);
            }
        }
        for ids in [&upstream, &turns, &ids] {
            for ids in ids.chunks(BATCH) {
                record::Entity::delete_many()
                    .filter(record::Column::Id.is_in(ids))
                    .filter(closed.clone())
                    .exec(&tx)
                    .await
                    .map_err(database)?;
            }
        }
        tx.commit().await.map_err(database)?;
        Ok(ids.len() as u64)
    }
}
