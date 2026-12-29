use super::{
    Account, Error, Member, Operator, Organization, Result, Role, access,
    entity::{client_account, key, member, organization, session},
    grant::revoke_grants,
};
use crate::{Store, database, entity::user, insert_new};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, IntoActiveModel,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Expr, OnConflict},
};

/// Creating, enabling and listing organizations is up to the platform. Owners
/// and administrators manage members within [`Role::manages`]. Their rights are
/// checked in the same transaction as the change.
impl Store {
    /// The ID is permanent.
    pub async fn create_organization(&self, id: &str, name: &str, owner_id: &str) -> Result<()> {
        let tx = self.begin().await?;
        find_user(&tx, owner_id).await?;
        let row = Organization {
            id: id.to_owned(),
            name: name.to_owned(),
            enabled: true,
        };
        if !insert_new(&tx, row).await? {
            return Err(crate::Error::Conflict.into());
        }
        let owner = Member {
            organization_id: id.to_owned(),
            user_id: owner_id.to_owned(),
            role: Role::Owner,
        };
        insert_new(&tx, owner).await?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    pub async fn organization(&self, id: &str) -> crate::Result<Option<Organization>> {
        organization::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(database)
    }

    /// Ordered by ID. Pass the last ID of the previous page as `after`.
    pub async fn organizations(
        &self,
        after: Option<&str>,
        limit: u64,
    ) -> crate::Result<Vec<Organization>> {
        organization::Entity::find()
            .filter(organization::Column::Id.gt(after.unwrap_or_default()))
            .order_by_asc(organization::Column::Id)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(database)
    }

    pub async fn rename_organization(
        &self,
        operator: Operator<'_>,
        id: &str,
        name: &str,
    ) -> Result<()> {
        let tx = self.begin().await?;
        if !manager(&tx, operator, id).await?.administers() {
            return Err(Error::Forbidden);
        }
        organization::Entity::update_many()
            .col_expr(organization::Column::Name, Expr::value(name))
            .filter(organization::Column::Id.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    /// Returns whether the organization exists. Disabling it blocks its keys,
    /// grants and sessions until it is enabled again.
    pub async fn set_organization_enabled(&self, id: &str, enabled: bool) -> crate::Result<bool> {
        let updated = organization::Entity::update_many()
            .col_expr(organization::Column::Enabled, Expr::value(enabled))
            .filter(organization::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(database)?;
        Ok(updated.rows_affected == 1)
    }

    /// Delete an organization for good. Its keys and grants are revoked, its
    /// usage stays.
    pub async fn delete_organization(&self, id: &str) -> Result<()> {
        let tx = self.begin().await?;
        manager(&tx, Operator::Platform, id).await?;
        // Waits for keys and bindings being added, so the statements below see them.
        member::Entity::delete_many()
            .filter(member::Column::OrganizationId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        key::Entity::update_many()
            .col_expr(key::Column::Revoked, Expr::value(true))
            .col_expr(key::Column::Sealed, Expr::value(None::<Vec<u8>>))
            .filter(key::Column::OrganizationId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        client_account::Entity::delete_many()
            .filter(client_account::Column::OrganizationId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        revoke_grants(
            &tx,
            "SELECT grant_id FROM gproxy_grant_bindings WHERE organization_id = $1",
            [id.into()],
        )
        .await?;
        organization::Entity::delete_by_id(id)
            .exec(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    /// Delete a user for good, unless an organization would lose its only
    /// owner. Keys, grants and sessions end, the usage stays.
    pub async fn delete_user(&self, id: &str) -> Result<()> {
        let tx = self.begin().await?;
        user::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&tx)
            .await
            .map_err(database)?
            .ok_or(Error::NotFound)?;
        let owned = member::Entity::find()
            .filter(member::Column::UserId.eq(id))
            .filter(member::Column::Role.eq(Role::Owner))
            .order_by_asc(member::Column::OrganizationId)
            .all(&tx)
            .await
            .map_err(database)?;
        for row in owned {
            manager(&tx, Operator::Platform, &row.organization_id).await?;
            keep_owner(&tx, &row.organization_id, id).await?;
        }
        member::Entity::delete_many()
            .filter(member::Column::UserId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        key::Entity::update_many()
            .col_expr(key::Column::Revoked, Expr::value(true))
            .col_expr(key::Column::Sealed, Expr::value(None::<Vec<u8>>))
            .filter(key::Column::UserId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        client_account::Entity::delete_many()
            .filter(client_account::Column::UserId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        revoke_grants(
            &tx,
            "SELECT grant_id FROM gproxy_grant_bindings WHERE user_id = $1
             UNION SELECT grant_id FROM gproxy_oauth_entries
             WHERE user_id = $1 AND grant_id IS NOT NULL",
            [id.into()],
        )
        .await?;
        session::Entity::delete_many()
            .filter(session::Column::UserId.eq(id))
            .exec(&tx)
            .await
            .map_err(database)?;
        user::Entity::delete_by_id(id)
            .exec(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    pub async fn members(&self, organization_id: &str) -> crate::Result<Vec<Member>> {
        member::Entity::find()
            .filter(member::Column::OrganizationId.eq(organization_id))
            .order_by_asc(member::Column::UserId)
            .all(&self.db)
            .await
            .map_err(database)
    }

    /// The organizations a user can select besides the personal account.
    pub async fn memberships(&self, user_id: &str) -> crate::Result<Vec<(Organization, Role)>> {
        let rows = member::Entity::find()
            .find_also_related(organization::Entity)
            .filter(member::Column::UserId.eq(user_id))
            .filter(organization::Column::Enabled.eq(true))
            .order_by_asc(member::Column::OrganizationId)
            .all(&self.db)
            .await
            .map_err(database)?;
        Ok(rows
            .into_iter()
            .filter_map(|(member, organization)| Some((organization?, member.role)))
            .collect())
    }

    /// Add a registered user, or change the role of a member.
    pub async fn set_member(
        &self,
        operator: Operator<'_>,
        organization_id: &str,
        user_id: &str,
        role: Role,
    ) -> Result<()> {
        let tx = self.begin().await?;
        let manager = manager(&tx, operator, organization_id).await?;
        let current = find_role(&tx, organization_id, user_id).await?;
        if !manager.manages(role) || current.is_some_and(|current| !manager.manages(current)) {
            return Err(Error::Forbidden);
        }
        match current {
            None => find_user(&tx, user_id).await?,
            Some(Role::Owner) if role != Role::Owner => {
                keep_owner(&tx, organization_id, user_id).await?;
            }
            Some(_) => {}
        }
        let row = Member {
            organization_id: organization_id.to_owned(),
            user_id: user_id.to_owned(),
            role,
        };
        member::Entity::insert(row.into_active_model())
            .on_conflict(
                OnConflict::columns([member::Column::OrganizationId, member::Column::UserId])
                    .update_column(member::Column::Role)
                    .to_owned(),
            )
            .exec_without_returning(&tx)
            .await
            .map_err(database)?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }

    /// Remove a member, or leave as one. The user's keys and grants in this
    /// organization are revoked for good, also if the user joins again.
    pub async fn remove_member(
        &self,
        operator: Operator<'_>,
        organization_id: &str,
        user_id: &str,
    ) -> Result<()> {
        let tx = self.begin().await?;
        let manager = manager(&tx, operator, organization_id).await?;
        let current = find_role(&tx, organization_id, user_id).await?;
        let current = current.ok_or(Error::NotFound)?;
        if operator != Operator::User(user_id) && !manager.manages(current) {
            return Err(Error::Forbidden);
        }
        if current == Role::Owner {
            keep_owner(&tx, organization_id, user_id).await?;
        }
        // Waits for keys and bindings being added, so the statements below see them.
        member::Entity::delete_by_id((organization_id.to_owned(), user_id.to_owned()))
            .exec(&tx)
            .await
            .map_err(database)?;
        key::Entity::update_many()
            .col_expr(key::Column::Revoked, Expr::value(true))
            .filter(key::Column::OrganizationId.eq(organization_id))
            .filter(key::Column::UserId.eq(user_id))
            .exec(&tx)
            .await
            .map_err(database)?;
        client_account::Entity::delete_many()
            .filter(client_account::Column::OrganizationId.eq(organization_id))
            .filter(client_account::Column::UserId.eq(user_id))
            .exec(&tx)
            .await
            .map_err(database)?;
        revoke_grants(
            &tx,
            "SELECT grant_id FROM gproxy_grant_bindings
             WHERE organization_id = $1 AND user_id = $2",
            [organization_id.into(), user_id.into()],
        )
        .await?;
        tx.commit().await.map_err(database)?;
        Ok(())
    }
}

/// The role to act with. Locks the organization, so that changes to its
/// members happen one after another.
async fn manager(
    tx: &DatabaseTransaction,
    operator: Operator<'_>,
    organization_id: &str,
) -> Result<Role> {
    organization::Entity::find_by_id(organization_id)
        .lock_exclusive()
        .one(tx)
        .await
        .map_err(database)?
        .ok_or(Error::NotFound)?;
    let Operator::User(user_id) = operator else {
        return Ok(Role::Owner);
    };
    let account = Account {
        user_id: user_id.to_owned(),
        organization_id: Some(organization_id.to_owned()),
    };
    access::session(tx, &account)
        .await?
        .and_then(|caller| caller.role)
        .ok_or(Error::Forbidden)
}

async fn find_role(
    tx: &DatabaseTransaction,
    organization_id: &str,
    user_id: &str,
) -> crate::Result<Option<Role>> {
    let row = member::Entity::find_by_id((organization_id.to_owned(), user_id.to_owned()))
        .one(tx)
        .await
        .map_err(database)?;
    Ok(row.map(|row| row.role))
}

async fn find_user(tx: &impl ConnectionTrait, id: &str) -> Result<()> {
    user::Entity::find_by_id(id)
        .one(tx)
        .await
        .map_err(database)?
        .map(|_| ())
        .ok_or(Error::NotFound)
}

async fn keep_owner(
    tx: &DatabaseTransaction,
    organization_id: &str,
    leaving_id: &str,
) -> Result<()> {
    let others = member::Entity::find()
        .filter(member::Column::OrganizationId.eq(organization_id))
        .filter(member::Column::Role.eq(Role::Owner))
        .filter(member::Column::UserId.ne(leaving_id))
        .count(tx)
        .await
        .map_err(database)?;
    (others > 0).then_some(()).ok_or(Error::LastOwner)
}
