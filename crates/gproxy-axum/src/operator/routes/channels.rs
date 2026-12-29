//! Operator-only account operations. A pending code, verifier or device secret
//! never travels to the console or into a published configuration.
use super::*;
use crate::operator::TokenDigest;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gproxy::channel::builtin::{
    self, Challenge, Login, LoginRequest, Material, Progress, QuotaReport, Redeem, Redeemed, Resets,
};
use std::time::{Duration, Instant};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/channels" => catalog;
    post "/admin/api/operator/profiles/{name}/credentials/{id}/quota" => quota;
    post "/admin/api/operator/profiles/{name}/credentials/{id}/refresh" => refresh;
    get "/admin/api/operator/profiles/{name}/credentials/{id}/resets" => resets;
    post "/admin/api/operator/profiles/{name}/credentials/{id}/resets" => reset;
    put "/admin/api/operator/profiles/{name}/credentials/{id}/paid-usage" => paid_usage;
    post "/admin/api/operator/profiles/{name}/credentials/{id}/login" => start;
    post "/admin/api/operator/profiles/{name}/credentials/{id}/finish" => finish;
}

async fn catalog(user: User) -> Reply<Vec<builtin::ChannelInfo>> {
    user.authorize(Action::ManageCredentials, None)
        .or_else(|_| user.authorize(Action::ViewConfiguration, None))?;
    Ok(Json(builtin::channel_info().collect()))
}

pub(super) fn import(
    base: Option<&str>,
    current: Option<&Material>,
    channel: Option<String>,
    secret: Option<String>,
    kind: Option<String>,
    fields: Option<BTreeMap<String, String>>,
) -> Result<String, Failure> {
    let material = match (channel, secret, kind, fields) {
        (None, Some(text), None, None) => return Ok(text),
        (Some(channel), Some(text), None, None) => Material::import(&channel, &text, base, current),
        (Some(channel), None, Some(kind), Some(fields)) => {
            Material::from_fields(&channel, &kind, fields, base, current)
        }
        _ => {
            return Err(invalid(
                "secret",
                "provide either a secret or the channel, credential kind and fields",
            ));
        }
    }
    .map_err(|reason| invalid("secret", reason))?;
    serde_json::to_string(&material).map_err(|_| Failure(ManagementError::Unavailable))
}

async fn quota(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
) -> Reply<QuotaReport> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(channels.quota(&op.manager, &name, &id).await?))
}

/// Renews the sign-in at the vendor now, even if it has not expired.
async fn refresh(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
) -> Done {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    channels.refresh(&op.manager, &name, &id).await?;
    Ok(NoContent)
}

async fn resets(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
) -> Reply<Resets> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(channels.resets(&op.manager, &name, &id).await?))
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
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SetPaidUsage"))]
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
    })
    .await?;
    Ok(NoContent)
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
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "StartLogin", optional_fields = nullable))]
struct Start {
    flow: LoginRequest,
    expected_version: Option<i64>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LoginStarted"))]
struct Started {
    /// Names this login when it is finished.
    session: String,
    challenge: Challenge,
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
) -> Reply<Started> {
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
        .account_provider(&op.manager.snapshot(), &name, &id)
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
    if logins.len() >= 1024 {
        return Err(ManagementError::Unavailable.into());
    }
    logins.insert(session.clone(), pending);
    Ok(Json(Started { session, challenge }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "FinishLogin", optional_fields = nullable))]
struct Finish {
    session: String,
    callback_url: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LoginProgress"))]
enum Finished {
    Pending { interval_secs: u64 },
    Ready { credential: Version },
}

async fn finish(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    headers: HeaderMap,
    input: Body<Finish>,
) -> Reply<Finished> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let input = body(input)?;
    let token = owner(&headers)?;
    let (mut pending, callback) = {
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
        let callback = login
            .login
            .callback(input.callback_url.as_deref())
            .map_err(|e| invalid("callback_url", e))?;
        (
            logins
                .remove(&input.session)
                .ok_or(ManagementError::NotFound)?,
            callback,
        )
    };
    let provider = op
        .channels
        .as_ref()
        .ok_or(ManagementError::Unavailable)?
        .account_provider(&op.manager.snapshot(), &name, &id)
        .await?;
    match provider
        .finish(&mut pending.login, callback)
        .await
        .map_err(|e| invalid("login", e))?
    {
        Progress::Pending(interval) => {
            op.logins
                .lock()
                .map_err(|_| ManagementError::Unavailable)?
                .insert(input.session, pending);
            Ok(Json(Finished::Pending {
                interval_secs: interval,
            }))
        }
        Progress::Ready(material) => {
            let secret =
                serde_json::to_string(&material).map_err(|_| ManagementError::Unavailable)?;
            let Json(credential) = put_secret(&op, id, &secret, pending.expected).await?;
            Ok(Json(Finished::Ready { credential }))
        }
    }
}
