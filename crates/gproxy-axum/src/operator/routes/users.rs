//! Accounts of the console, seen by the platform and by their owners.
use super::*;
use crate::management::Replacement;
use gproxy::management::accounts::Owner;
use gproxy::{
    management::{
        Page,
        accounts::{AccountAccess, IssuedKey, KeySecret, Membership},
    },
    store::identity::{Account, Key, KeyPrefix, KeySettings},
};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    put "/admin/api/operator/password" => change_password;
    get "/admin/api/operator/access" => access;
    get "/admin/api/operator/users" => users;
    post "/admin/api/operator/users" => create_user;
    delete "/admin/api/operator/users/{id}" => delete_user;
    put "/admin/api/operator/users/{id}/password" => reset_password;
    put "/admin/api/operator/users/{id}/enabled" => enable_user;
    delete "/admin/api/operator/users/{id}/sessions" => end_sessions;
    get "/admin/api/operator/users/{id}/organizations" => organizations;
    get "/admin/api/operator/users/{id}/keys" => keys;
    post "/admin/api/operator/users/{id}/keys" => create_key;
    post "/admin/api/operator/users/{id}/keys/{key}/secret" => key_secret;
    put "/admin/api/operator/users/{id}/keys/{key}" => update_key;
    delete "/admin/api/operator/users/{id}/keys/{key}" => revoke_key;
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct ConsoleUser {
    id: String,
    username: String,
    enabled: bool,
    has_password: bool,
    /// May see the configuration.
    administrator: bool,
    /// The first administrator, whom nobody can disable.
    initial: bool,
}

async fn users(State(op): State<Operator>, user: User) -> Reply<Vec<ConsoleUser>> {
    user.authorize(Action::ManageUsers, None)?;
    let rows = op.manager.store().console_users().await?;
    let mut users = Vec::with_capacity(rows.len());
    for (id, name, enabled, has_password) in rows {
        users.push(ConsoleUser {
            administrator: user.administers(&id)?,
            initial: id == op.user_id(),
            username: name.unwrap_or_else(|| id.clone()),
            id,
            enabled,
            has_password,
        });
    }
    Ok(Json(users))
}

async fn password_hash(password: String) -> Result<String, Failure> {
    super::super::passwords::hash(password)
        .await
        .map_err(|e| match e {
            StatusCode::BAD_REQUEST => invalid("password", "use 8 to 1024 characters"),
            _ => ManagementError::Unavailable.into(),
        })
}

async fn create_user(
    State(op): State<Operator>,
    user: User,
    request: Body<super::super::SignInPassword>,
) -> Result<Created<()>, Failure> {
    user.authorize(Action::ManageUsers, None)?;
    let form = body(request)?;
    let name = form.username.trim();
    if name.is_empty()
        || name.len() > 128
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.@".contains(c))
        || matches!(name, "." | "..")
    {
        return Err(invalid("username", "invalid username"));
    }
    crate::audit::object(name);
    // Rules can already name the user, such as those of a deleted one.
    user.authorize_over(name, Action::ManageUsers)?;
    let hash = password_hash(form.password).await?;
    if !op
        .manager
        .store()
        .create_console_user(name.to_owned(), hash)
        .await?
    {
        return Err(ManagementError::Conflict {
            reason: "username is taken".into(),
        }
        .into());
    }
    Ok(Created(()))
}

async fn reset_password(
    State(op): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<super::super::passwords::Password>,
) -> Done {
    user.authorize_over(&id, Action::ManageUsers)?;
    let own = user.user_id() == id;
    if (id == op.user_id() && !own) || (own && !user.unrestricted()) {
        return Err(ManagementError::Forbidden.into());
    }
    let hash = password_hash(body(request)?.password).await?;
    if !op
        .manager
        .store()
        .set_console_password(&id, hash, false)
        .await?
    {
        return Err(ManagementError::NotFound.into());
    }
    op.store().end_sessions(&id, None).await?;
    Ok(NoContent)
}

async fn enable_user(
    State(operator): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<Enabled>,
) -> Done {
    user.authorize_over(&id, Action::ManageUsers)?;
    let enabled = body(request)?.enabled;
    if !enabled && id == operator.user_id() {
        return Err(Failure(ManagementError::Conflict {
            reason: "the operator cannot disable itself".into(),
        }));
    }
    let store = operator.manager.store();
    if store.user_enabled(&id).await?.is_none() {
        return Err(Failure(ManagementError::NotFound));
    }
    store.set_user_enabled(&id, enabled).await?;
    if !enabled {
        operator.store().end_sessions(&id, None).await?;
    }
    Ok(NoContent)
}

async fn delete_user(State(op): State<Operator>, user: User, Path(id): Path<String>) -> Done {
    user.authorize_over(&id, Action::ManageUsers)?;
    if id == op.user_id() || id == user.user_id() {
        return Err(Failure(ManagementError::Conflict {
            reason: "you cannot delete yourself or the first administrator".into(),
        }));
    }
    op.store().delete_user(&id).await?;
    user.release_credentials(&Owner::User(id)).await?;
    Ok(NoContent)
}

/// End every session of a user. Keys keep working.
async fn end_sessions(State(op): State<Operator>, user: User, Path(id): Path<String>) -> Done {
    user.authorize_over(&id, Action::ManageUsers)?;
    op.store().end_sessions(&id, None).await?;
    Ok(NoContent)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct ChangePassword {
    current: String,
    password: String,
}

/// Other sessions of the user end.
async fn change_password(
    State(op): State<Operator>,
    user: User,
    headers: HeaderMap,
    request: Body<ChangePassword>,
) -> Done {
    if !user.interactive() {
        return Err(ManagementError::Forbidden.into());
    }
    let form = body(request)?;
    let id = user.user_id();
    let store = op.manager.store();
    let stored = store.console_password(id).await?;
    super::super::passwords::verify(form.current, stored.map(|hash| (id.to_owned(), hash)))
        .await
        .map_err(|error| match error {
            StatusCode::UNAUTHORIZED => invalid("current", "wrong password"),
            _ => ManagementError::Unavailable.into(),
        })?;
    let hash = password_hash(form.password).await?;
    store.set_console_password(id, hash, false).await?;
    let current = bearer(&headers).ok().map(digest);
    store.end_sessions(id, current.as_ref()).await?;
    Ok(NoContent)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AccessQuery", optional_fields = nullable))]
struct Whose {
    /// Without one, what the organization uses as a whole.
    user_id: Option<String>,
    organization_id: Option<String>,
}

async fn access(user: User, Query(whose): Query<Whose>) -> Reply<AccountAccess> {
    if whose.user_id.is_none() && whose.organization_id.is_none() {
        return Err(invalid("user_id", "name a user or an organization"));
    }
    let access = user.account_access(whose.user_id, whose.organization_id);
    Ok(Json(access.await?))
}

async fn organizations(user: User, Path(id): Path<String>) -> Reply<Vec<Membership>> {
    Ok(Json(user.user_organizations(&id).await?))
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "KeyPage", optional_fields = nullable))]
struct After {
    cursor: Option<String>,
}

async fn keys(user: User, Path(id): Path<String>, Query(after): Query<After>) -> Reply<Page<Key>> {
    Ok(Json(user.user_keys(&id, after.cursor.as_deref()).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CreateUserKey", optional_fields = nullable))]
struct NewKey {
    organization_id: Option<String>,
    name: String,
    prefix: Option<KeyPrefix>,
    policy_id: Option<String>,
    expires_at_ms: Option<i64>,
}

async fn create_key(user: User, Path(id): Path<String>, request: Body<NewKey>) -> Reply<IssuedKey> {
    let key = body(request)?;
    let account = Account {
        user_id: id,
        organization_id: key.organization_id,
    };
    let settings = KeySettings {
        name: key.name,
        policy_id: key.policy_id,
        expires_at_ms: key.expires_at_ms,
    };
    let prefix = key.prefix.unwrap_or_default();
    let issued = user.create_user_key(&account, prefix, settings).await?;
    crate::audit::object(&issued.key.id);
    Ok(Json(issued))
}

async fn update_key(
    user: User,
    Path((id, key)): Path<(String, String)>,
    request: Body<Replacement>,
) -> Done {
    let settings = body(request)?.into();
    user.update_user_key(&id, &key, settings).await?;
    Ok(NoContent)
}

async fn key_secret(user: User, Path((id, key)): Path<(String, String)>) -> Reply<KeySecret> {
    Ok(Json(user.user_key_secret(&id, &key).await?))
}

async fn revoke_key(user: User, Path((id, key)): Path<(String, String)>) -> Done {
    user.revoke_user_key(&id, &key).await?;
    Ok(NoContent)
}
