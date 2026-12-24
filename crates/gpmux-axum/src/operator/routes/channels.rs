//! Operator-only account operations. A pending code, verifier or device secret
//! never travels to the console or into a published configuration.
use super::*;
use crate::operator::{MAX_SESSIONS, TokenDigest};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gpmux::channel::builtin::{
    self, Login, LoginRequest, Material, Progress, Redeem, Redeemed, Resets,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) fn routes() -> Router<Operator> {
    Router::new()
        .route("/admin/api/operator/channels", get(catalog))
        .route(
            "/admin/api/operator/profiles/{name}/credentials/{id}/quota",
            post(quota),
        )
        .route(
            "/admin/api/operator/profiles/{name}/credentials/{id}/resets",
            get(resets).post(reset),
        )
        .route(
            "/admin/api/operator/profiles/{name}/credentials/{id}/paid-usage",
            put(paid_usage),
        )
        .route(
            "/admin/api/operator/profiles/{name}/credentials/{id}/login",
            post(start),
        )
        .route(
            "/admin/api/operator/profiles/{name}/credentials/{id}/finish",
            post(finish),
        )
}

async fn catalog(user: User) -> Reply<Vec<builtin::ChannelDescriptor>> {
    user.authorize(Action::ManageCredentials, None)?;
    Ok(Json(builtin::catalog().collect()))
}

pub(super) fn import(channel: Option<String>, secret: String) -> Result<String, Failure> {
    let Some(channel) = channel else {
        return Ok(secret);
    };
    let material = Material::import(&channel, &secret, None).map_err(|e| invalid("secret", e))?;
    serde_json::to_string(&material).map_err(|_| Failure(ManagementError::Unavailable))
}

async fn quota(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
) -> Reply<Value> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(channels.quota(&op.manager, &name, &id).await?))
}

async fn resets(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
) -> Reply<Resets> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(channels.resets(&name, &id).await?))
}

/// Spends a reset credit of the upstream account.
async fn reset(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    request: Body<Redeem>,
) -> Reply<Redeemed> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let request = body(request)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    tracing::info!(credential = %id, program = %request.program, "quota reset requested");
    Ok(Json(
        channels.reset(&op.manager, &name, &id, request).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PaidUsage {
    allowed: bool,
}

/// Publishes a configuration revision, so it also takes
/// `manage_configuration`.
async fn paid_usage(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    request: Body<PaidUsage>,
) -> Done {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let allowed = body(request)?.allowed;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    if !channels.paid_usage(&name, &id)? && allowed {
        return Err(invalid("profile", "the channel has no paid usage"));
    }
    let snapshot = op.manager.snapshot();
    let mut document = snapshot.document.clone();
    document
        .accounting
        .credentials
        .entry(id.clone())
        .or_default()
        .allow_paid_usage = allowed;
    user.publish(Publish {
        expected_revision: snapshot.revision,
        value: document,
        reason: format!(
            "{} paid usage of credential {id}",
            if allowed { "allow" } else { "forbid" }
        ),
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::operator) struct Pending {
    owner: TokenDigest,
    profile: String,
    credential: String,
    expected: Option<i64>,
    expiry: Instant,
    login: Login,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    flow: LoginRequest,
    expected_version: Option<i64>,
}

fn owner(headers: &HeaderMap) -> Result<TokenDigest, Failure> {
    Ok(digest(
        bearer(headers).map_err(|_| ManagementError::Forbidden)?,
    ))
}

async fn start(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    headers: HeaderMap,
    input: Body<Start>,
) -> Reply<Value> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let input = body(input)?;
    if let LoginRequest::AuthorizationCode { redirect_uri, .. } = &input.flow
        && !redirect_uri.is_empty()
    {
        let uri = url::Url::parse(redirect_uri)
            .map_err(|_| invalid("redirect_uri", "expected a callback URL"))?;
        if !(uri.scheme() == "https"
            || uri.scheme() == "http"
                && matches!(uri.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
            || !uri.username().is_empty()
            || uri.password().is_some()
            || uri.fragment().is_some()
        {
            return Err(invalid(
                "redirect_uri",
                "use HTTPS or loopback HTTP without credentials or a fragment",
            ));
        }
    }
    let provider = op
        .channels
        .as_ref()
        .ok_or(ManagementError::Unavailable)?
        .account_provider(&name, &id)
        .await?;
    if current_version(&op, &id).await? != input.expected_version {
        return Err(ManagementError::Conflict {
            reason: "credential version changed".into(),
        }
        .into());
    }
    let (login, challenge) = provider
        .login(input.flow)
        .await
        .map_err(|e| invalid("flow", e))?;
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| ManagementError::Unavailable)?;
    let session = URL_SAFE_NO_PAD.encode(random);
    let now = Instant::now();
    let pending = Pending {
        owner: owner(&headers)?,
        profile: name,
        credential: id,
        expected: input.expected_version,
        expiry: now + Duration::from_secs(900),
        login,
    };
    let mut logins = op.logins.lock().map_err(|_| ManagementError::Unavailable)?;
    logins.retain(|_, v| v.expiry > now);
    if logins.len() >= MAX_SESSIONS {
        return Err(ManagementError::Unavailable.into());
    }
    logins.insert(session.clone(), pending);
    Ok(Json(json!({"session":session,"challenge":challenge})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    session: String,
    callback_url: Option<String>,
}

async fn finish(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    headers: HeaderMap,
    input: Body<Finish>,
) -> Reply<Value> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let input = body(input)?;
    let token = owner(&headers)?;
    let mut pending = {
        let mut logins = op.logins.lock().map_err(|_| ManagementError::Unavailable)?;
        let login = logins
            .get(&input.session)
            .ok_or(ManagementError::NotFound)?;
        if login.owner != token
            || login.profile != name
            || login.credential != id
            || login.expiry <= Instant::now()
        {
            return Err(ManagementError::NotFound.into());
        }
        logins
            .remove(&input.session)
            .ok_or(ManagementError::NotFound)?
    };
    let provider = op
        .channels
        .as_ref()
        .ok_or(ManagementError::Unavailable)?
        .account_provider(&name, &id)
        .await?;
    match provider
        .finish(&mut pending.login, input.callback_url.as_deref())
        .await
        .map_err(|e| invalid("login", e))?
    {
        Progress::Pending(interval) => {
            op.logins
                .lock()
                .map_err(|_| ManagementError::Unavailable)?
                .insert(input.session, pending);
            Ok(Json(json!({"status":"pending","interval_secs":interval})))
        }
        Progress::Ready(material) => {
            let secret =
                serde_json::to_string(&material).map_err(|_| ManagementError::Unavailable)?;
            let Json(version) = put_secret(&op, id, &secret, pending.expected).await?;
            Ok(Json(json!({"status":"ready","credential":version})))
        }
    }
}
