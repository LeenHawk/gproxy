//! User IDs are stable billing principals. Only the username is used to sign in.
use crate::{Result, Store, database, entity::user, insert_new};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, sea_query::Expr};

impl Store {
    pub async fn console_users(&self) -> Result<Vec<(String, Option<String>, bool, bool)>> {
        let rows = user::Entity::find()
            .order_by_asc(user::Column::Id)
            .all(&self.db)
            .await
            .map_err(database)?;
        Ok(rows
            .into_iter()
            .map(|u| (u.id, u.username, u.enabled, u.password_hash.is_some()))
            .collect())
    }

    pub async fn needs_password(&self, id: &str) -> Result<bool> {
        Ok(user::Entity::find_by_id(id)
            .filter(user::Column::Enabled.eq(true))
            .filter(user::Column::PasswordHash.is_null())
            .one(&self.db)
            .await
            .map_err(database)?
            .is_some())
    }

    pub async fn password_login(&self, username: &str) -> Result<Option<(String, String)>> {
        let user = user::Entity::find()
            .filter(user::Column::Username.eq(username))
            .filter(user::Column::Enabled.eq(true))
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(user.and_then(|u| Some((u.id, u.password_hash?))))
    }

    pub async fn console_password(&self, id: &str) -> Result<Option<String>> {
        let user = user::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(user.and_then(|user| user.password_hash))
    }

    pub async fn create_console_user(&self, username: String, hash: String) -> Result<bool> {
        insert_new(
            &self.db,
            user::Model {
                id: username.clone(),
                username: Some(username),
                enabled: true,
                password_hash: Some(hash),
            },
        )
        .await
    }

    /// Initial setup may only fill an empty password. An explicit reset
    /// invalidates the previous hash even for a disabled account.
    pub async fn set_console_password(
        &self,
        id: &str,
        hash: String,
        initial: bool,
    ) -> Result<bool> {
        let mut update = user::Entity::update_many()
            .col_expr(user::Column::PasswordHash, Expr::value(hash))
            .col_expr(user::Column::Username, Expr::cust("COALESCE(username, id)"))
            .filter(user::Column::Id.eq(id));
        if initial {
            update = update.filter(user::Column::PasswordHash.is_null());
        }
        Ok(update.exec(&self.db).await.map_err(database)?.rows_affected == 1)
    }

    pub async fn import_console_identity(
        &self,
        id: &str,
        username: String,
        hash: Option<String>,
    ) -> Result<()> {
        user::Entity::update_many()
            .col_expr(user::Column::Username, Expr::value(username))
            .col_expr(user::Column::PasswordHash, Expr::value(hash))
            .filter(user::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(())
    }
}
