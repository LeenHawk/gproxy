//! Who changed what through the management routes, and with what result.
use crate::{Result, Store, database};
use entity::{Column, Entity};
use sea_orm::{
    ActiveValue::NotSet, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    QuerySelect,
};

pub use entity::Model as AuditEvent;

pub(crate) mod entity {
    use sea_orm::entity::prelude::*;
    use serde::Serialize;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_audit_events")]
    #[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AuditEvent"))]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        #[sea_orm(indexed)]
        pub at_ms: i64,
        /// None for a sign-in that failed.
        #[sea_orm(indexed)]
        pub user_id: Option<String>,
        /// None for a console session.
        pub key_id: Option<String>,
        pub organization_id: Option<String>,
        pub client_ip: Option<String>,
        /// Method and route, such as `PUT /operator/users/{id}/enabled`.
        pub operation: String,
        pub object: Option<String>,
        pub detail: Option<String>,
        /// HTTP status of the answer.
        pub status: i32,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Filters are combined. Events are returned newest first.
#[derive(Debug, Clone, Copy, Default)]
pub struct AuditQuery<'a> {
    pub user_id: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub object: Option<&'a str>,
    pub succeeded: Option<bool>,
    /// ID of the last event of the previous page.
    pub before: Option<i64>,
    pub limit: u64,
}

impl Store {
    /// The ID of the event is ignored.
    pub async fn add_audit_event(&self, event: AuditEvent) -> Result<()> {
        let mut row = event.into_active_model();
        row.id = NotSet;
        Entity::insert(row)
            .exec_without_returning(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }

    pub async fn audit_events(&self, query: AuditQuery<'_>) -> Result<Vec<AuditEvent>> {
        let mut rows = Entity::find();
        for (column, value) in [
            (Column::UserId, query.user_id),
            (Column::Operation, query.operation),
            (Column::Object, query.object),
        ] {
            if let Some(value) = value {
                rows = rows.filter(column.eq(value));
            }
        }
        rows = match query.succeeded {
            Some(true) => rows.filter(Column::Status.lt(400)),
            Some(false) => rows.filter(Column::Status.gte(400)),
            None => rows,
        };
        if let Some(id) = query.before {
            rows = rows.filter(Column::Id.lt(id));
        }
        rows.order_by_desc(Column::Id)
            .limit(query.limit)
            .all(&self.db)
            .await
            .map_err(database)
    }

    pub(crate) async fn prune_audit_events(&self, before_ms: i64) -> Result<u64> {
        let deleted = Entity::delete_many()
            .filter(Column::AtMs.lt(before_ms))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(deleted.rows_affected)
    }
}
