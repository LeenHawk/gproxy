//! The instance's public base URL as a setting, beside its boot configuration.
use crate::entity::config::setting;
use gproxy_seaorm::{
    SchemaProbeExt,
    sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager},
};
use sea_orm::{DbErr, EntityName, Schema, sea_query::Table};

pub struct Migration;
impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m20261221_000001_public_base_url"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let table = setting::Entity.table_name();
        let name = "public_base_url";
        if manager.probe_column(table, name).await? {
            return Ok(());
        }
        let definition =
            Schema::new(manager.get_database_backend()).create_table_from_entity(setting::Entity);
        let column = definition
            .get_columns()
            .iter()
            .find(|column| column.get_column_name() == name)
            .ok_or_else(|| DbErr::Migration(format!("settings.{name} missing from entity")))?;
        manager
            .alter_table(
                Table::alter()
                    .table(table)
                    .add_column(column.clone())
                    .to_owned(),
            )
            .await
    }
    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}
