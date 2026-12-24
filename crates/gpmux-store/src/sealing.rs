use crate::{Error, Result, Store, database, entity::sealing_key, insert_new};
use sea_orm::EntityTrait;

const CREDENTIALS: &str = "credentials";

impl Store {
    /// The key that seals upstream credentials handed to clients. The first
    /// instance creates it, and every other one reads the same value.
    pub async fn sealing_key(&self) -> Result<[u8; 32]> {
        if let Some(key) = self.read_sealing_key().await? {
            return Ok(key);
        }
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|_| Error::SealingKey)?;
        let row = sealing_key::Model {
            id: CREDENTIALS.into(),
            secret: secret.to_vec(),
        };
        if insert_new(&self.db, row).await? {
            return Ok(secret);
        }
        self.read_sealing_key().await?.ok_or(Error::Conflict)
    }

    async fn read_sealing_key(&self) -> Result<Option<[u8; 32]>> {
        let row = sealing_key::Entity::find_by_id(CREDENTIALS)
            .one(&self.db)
            .await
            .map_err(database)?;
        row.map(|row| row.secret.try_into().map_err(|_| Error::SealingKey))
            .transpose()
    }
}
