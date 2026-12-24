use super::{Account, Role, digest};
use crate::{Result, Store, database};
use gpmux_billing::{Access, Identity};
use gpmux_oauth::Grant;
use sea_orm::{ConnectionTrait, QueryResult, Statement, TryGetable, Value};
use serde::{Deserialize, Serialize};

/// Completes a query whose source `a` has a user and an organization.
macro_rules! active {
    () => {
        "
JOIN gpmux_users u ON u.id = a.user_id AND u.enabled
LEFT JOIN gpmux_organizations o ON o.id = a.organization_id AND o.enabled
LEFT JOIN gpmux_members m ON m.organization_id = o.id AND m.user_id = a.user_id
WHERE (a.organization_id IS NULL OR m.user_id IS NOT NULL)"
    };
}

macro_rules! key_by {
    ($column:literal) => {
        concat!(
            "SELECT a.id, a.user_id, a.organization_id, a.policy_id FROM gpmux_api_keys a",
            active!(),
            " AND a.",
            $column,
            " = $1 AND NOT a.revoked AND (a.expires_at_ms IS NULL OR a.expires_at_ms > $2)"
        )
    };
}

const SESSION: &str = concat!(
    "SELECT m.role FROM (
       SELECT CAST($1 AS TEXT) AS user_id, CAST($2 AS TEXT) AS organization_id
     ) a",
    active!()
);

/// A grant is usable while any of its codes or tokens is.
const GRANT: &str = concat!(
    "SELECT a.client_id, a.user_id, a.organization_id, a.key_id, k.policy_id FROM (
       SELECT grant_id, client_id, user_id, organization_id, key_id
       FROM gpmux_grant_bindings WHERE grant_id = $1
       UNION ALL
       SELECT e.grant_id, s.client_id, s.user_id, s.organization_id, s.key_id
       FROM gpmux_oauth_entries e JOIN gpmux_client_accounts s ON s.client_id = e.client_id
       WHERE e.grant_id = $1 AND e.user_id IS NULL
     ) a
     JOIN gpmux_oauth_clients c ON c.id = a.client_id AND c.enabled
     LEFT JOIN gpmux_api_keys k ON k.id = a.key_id AND NOT k.revoked
       AND (k.expires_at_ms IS NULL OR k.expires_at_ms > $2)",
    active!(),
    " AND (a.key_id IS NULL OR k.id IS NOT NULL)
      AND EXISTS (SELECT 1 FROM gpmux_oauth_entries e
        WHERE e.grant_id = a.grant_id AND NOT e.consumed AND e.expires_at_ms > $2)
      AND NOT EXISTS (SELECT 1 FROM gpmux_oauth_revocations r WHERE r.grant_id = a.grant_id)"
);

/// An authenticated identity with what policies and management need to know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    pub identity: Identity,
    /// Only for a session in an organization. Keys and grants carry no
    /// management rights.
    pub role: Option<Role>,
    /// Further limits set on the key. Refuse the call if the policy is unknown.
    pub policy_id: Option<String>,
}

impl Store {
    /// Check the account selected in a signed-in session, on every request.
    /// None if the user or organization is disabled or the user is not a member.
    pub async fn authenticate_session(&self, account: &Account) -> Result<Option<Caller>> {
        session(&self.db, account).await
    }

    pub async fn authenticate_key(&self, secret: &str, now_ms: i64) -> Result<Option<Caller>> {
        // Imported keys retain their original presentation and digest.
        if secret.is_empty() {
            return Ok(None);
        }
        let digest = digest(secret).to_vec();
        self.key(key_by!("digest"), digest.into(), now_ms).await
    }

    /// Pass the grant that `Issuer::authenticate` returned for this request.
    /// Its scopes, resources and actor remain for the host to enforce.
    pub async fn authenticate_grant(&self, grant: &Grant, now_ms: i64) -> Result<Option<Caller>> {
        self.grant(&grant.id, now_ms).await
    }

    /// Check an identity again before more work on its behalf. None if it lost
    /// access. This does not notice a rotated key, reduced client scopes or a
    /// disabled actor; authenticate the original secret again for those.
    pub async fn revalidate(&self, identity: &Identity, now_ms: i64) -> Result<Option<Caller>> {
        let caller = match &identity.access {
            Access::Session => {
                let account = Account {
                    user_id: identity.user_id.clone(),
                    organization_id: identity.organization_id.clone(),
                };
                session(&self.db, &account).await?
            }
            Access::Key(id) => self.key(key_by!("id"), id.into(), now_ms).await?,
            Access::Grant { id, .. } => self.grant(id, now_ms).await?,
        };
        Ok(caller.filter(|caller| caller.identity == *identity))
    }

    async fn key(&self, sql: &str, value: Value, now_ms: i64) -> Result<Option<Caller>> {
        let Some(row) = query(&self.db, sql, [value, now_ms.into()]).await? else {
            return Ok(None);
        };
        Ok(Some(Caller {
            identity: Identity {
                user_id: get(&row, "user_id")?,
                organization_id: get(&row, "organization_id")?,
                access: Access::Key(get(&row, "id")?),
            },
            role: None,
            policy_id: get(&row, "policy_id")?,
        }))
    }

    async fn grant(&self, id: &str, now_ms: i64) -> Result<Option<Caller>> {
        let Some(row) = query(&self.db, GRANT, [id.into(), now_ms.into()]).await? else {
            return Ok(None);
        };
        Ok(Some(Caller {
            identity: Identity {
                user_id: get(&row, "user_id")?,
                organization_id: get(&row, "organization_id")?,
                access: Access::Grant {
                    id: id.to_owned(),
                    client_id: get(&row, "client_id")?,
                    key_id: get(&row, "key_id")?,
                },
            },
            role: None,
            policy_id: get(&row, "policy_id")?,
        }))
    }
}

pub(super) async fn session(
    db: &impl ConnectionTrait,
    account: &Account,
) -> Result<Option<Caller>> {
    let values = [
        account.user_id.as_str().into(),
        account.organization_id.clone().into(),
    ];
    let Some(row) = query(db, SESSION, values).await? else {
        return Ok(None);
    };
    Ok(Some(Caller {
        identity: Identity {
            user_id: account.user_id.clone(),
            organization_id: account.organization_id.clone(),
            access: Access::Session,
        },
        role: get(&row, "role")?,
        policy_id: None,
    }))
}

async fn query(
    db: &impl ConnectionTrait,
    sql: &str,
    values: [Value; 2],
) -> Result<Option<QueryResult>> {
    let statement = Statement::from_sql_and_values(db.get_database_backend(), sql, values);
    db.query_one_raw(statement).await.map_err(database)
}

fn get<T: TryGetable>(row: &QueryResult, column: &str) -> Result<T> {
    row.try_get("", column).map_err(database)
}
