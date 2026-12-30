//! Encrypted values of the host, one per name.
use crate::{Result, Store, database, entity::document};
use sea_orm::{EntityTrait, IntoActiveModel, sea_query::OnConflict};

impl Store {
    pub async fn document(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let row = document::Entity::find_by_id(name)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(row.map(|row| row.ciphertext))
    }

    pub async fn put_document(&self, name: &str, ciphertext: Vec<u8>) -> Result<()> {
        let row = document::Model {
            name: name.into(),
            ciphertext,
        };
        document::Entity::insert(row.into_active_model())
            .on_conflict(
                OnConflict::column(document::Column::Name)
                    .update_column(document::Column::Ciphertext)
                    .to_owned(),
            )
            .exec_without_returning(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }
}
