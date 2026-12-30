use crate::{
    Error, Result, Store, database,
    entity::{channel_profile, credential, document, proxy_revision, sealing_key},
    identity::entity::key,
    insert_new,
};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};

const CREDENTIALS: &str = "credentials";

/// What the host encrypted with its master key.
#[derive(Debug, Clone, Copy)]
pub enum Sealed<'a> {
    Credential(&'a str),
    Profile(i64),
    Proxy(i64),
    Key(&'a str),
    Document(&'a str),
}

impl Store {
    /// Encrypt everything again, or nothing if one of the changes fails. None
    /// leaves a value as it is. Returns how many were changed.
    pub async fn reseal<E: From<Error>>(
        &self,
        change: impl Fn(Sealed<'_>, &[u8]) -> std::result::Result<Option<Vec<u8>>, E>,
    ) -> std::result::Result<u64, E> {
        let tx = self.begin().await?;
        let mut changed = 0;
        let rows = credential::Entity::find()
            .filter(credential::Column::Ciphertext.is_not_null())
            .all(&tx)
            .await
            .map_err(database)?;
        for row in rows {
            let sealed = row.ciphertext.unwrap_or_default();
            if let Some(next) = change(Sealed::Credential(&row.id), &sealed)? {
                let row = credential::ActiveModel {
                    id: Set(row.id),
                    ciphertext: Set(Some(next)),
                    ..Default::default()
                };
                credential::Entity::update(row)
                    .exec(&tx)
                    .await
                    .map_err(database)?;
                changed += 1;
            }
        }
        let rows = channel_profile::Entity::find()
            .all(&tx)
            .await
            .map_err(database)?;
        for row in rows {
            if let Some(next) = change(Sealed::Profile(row.revision), &row.ciphertext)? {
                let row = channel_profile::ActiveModel {
                    revision: Set(row.revision),
                    ciphertext: Set(next),
                    ..Default::default()
                };
                channel_profile::Entity::update(row)
                    .exec(&tx)
                    .await
                    .map_err(database)?;
                changed += 1;
            }
        }
        let rows = proxy_revision::Entity::find()
            .all(&tx)
            .await
            .map_err(database)?;
        for row in rows {
            if let Some(next) = change(Sealed::Proxy(row.revision), &row.ciphertext)? {
                let row = proxy_revision::ActiveModel {
                    revision: Set(row.revision),
                    ciphertext: Set(next),
                    ..Default::default()
                };
                proxy_revision::Entity::update(row)
                    .exec(&tx)
                    .await
                    .map_err(database)?;
                changed += 1;
            }
        }
        let rows = key::Entity::find()
            .filter(key::Column::Sealed.is_not_null())
            .all(&tx)
            .await
            .map_err(database)?;
        for row in rows {
            let sealed = row.sealed.unwrap_or_default();
            if let Some(next) = change(Sealed::Key(&row.id), &sealed)? {
                let row = key::ActiveModel {
                    id: Set(row.id),
                    sealed: Set(Some(next)),
                    ..Default::default()
                };
                key::Entity::update(row).exec(&tx).await.map_err(database)?;
                changed += 1;
            }
        }
        let rows = document::Entity::find().all(&tx).await.map_err(database)?;
        for row in rows {
            if let Some(next) = change(Sealed::Document(&row.name), &row.ciphertext)? {
                let row = document::ActiveModel {
                    name: Set(row.name),
                    ciphertext: Set(next),
                };
                document::Entity::update(row)
                    .exec(&tx)
                    .await
                    .map_err(database)?;
                changed += 1;
            }
        }
        tx.commit().await.map_err(database)?;
        Ok(changed)
    }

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
