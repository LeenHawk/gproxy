//! Operator-only account operations. A pending code, verifier or device secret
//! never travels to the console or into a published configuration.
use super::*;
use crate::operator::TokenDigest;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gproxy::channel::builtin::{
    self, Callback, Challenge, Login, LoginRequest, Material, Progress, QuotaReport, Redeem,
    Redeemed, Resets,
};
use gproxy::management::accounts::Owner;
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

/// The same for every installation, so any signed-in user may read it.
async fn catalog(_: User) -> Reply<Vec<builtin::ChannelInfo>> {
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
    session: TokenDigest,
    subject: Subject,
    expiry: Instant,
    login: Login,
}

/// What a sign-in is for.
#[derive(Clone, PartialEq)]
pub(super) enum Subject {
    Credential {
        profile: String,
        id: String,
        expected: Option<i64>,
    },
    /// A new credential of an account.
    Own {
        owner: Owner,
        provider: String,
        label: Option<String>,
    },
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
pub(super) struct Started {
    /// Names this login when it is finished.
    session: String,
    challenge: Challenge,
}

fn token(headers: &HeaderMap) -> Result<TokenDigest, Failure> {
    Ok(digest(
        bearer(headers).map_err(|_| ManagementError::Forbidden)?,
    ))
}

fn check_redirect(flow: &LoginRequest) -> Result<(), Failure> {
    let LoginRequest::AuthorizationCode { redirect_uri, .. } = flow else {
        return Ok(());
    };
    if redirect_uri.is_empty() {
        return Ok(());
    }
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
    Ok(())
}

/// Start a sign-in that only the same session can finish.
pub(super) async fn begin(
    op: &Operator,
    headers: &HeaderMap,
    provider: &builtin::Provider,
    flow: LoginRequest,
    subject: Subject,
) -> Result<Started, Failure> {
    check_redirect(&flow)?;
    let (login, challenge) = provider.login(flow).await.map_err(|e| invalid("flow", e))?;
    let session = random()?;
    let now = Instant::now();
    let pending = Pending {
        session: token(headers)?,
        subject,
        expiry: now + Duration::from_secs(900),
        login,
    };
    let mut logins = op.logins.lock().map_err(|_| ManagementError::Unavailable)?;
    logins.retain(|_, v| v.expiry > now);
    if logins.len() >= 1024 {
        return Err(ManagementError::Unavailable.into());
    }
    logins.insert(session.clone(), pending);
    Ok(Started { session, challenge })
}

/// 256 bits for an ID.
pub(super) fn random() -> Result<String, Failure> {
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| ManagementError::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(random))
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
    let subject = Subject::Credential {
        profile: name,
        id,
        expected: input.expected_version,
    };
    begin(&op, &headers, &provider, input.flow, subject)
        .await
        .map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "FinishLogin", optional_fields = nullable))]
pub(super) struct Finish {
    session: String,
    callback_url: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LoginProgress"))]
pub(super) enum Finished {
    Pending { interval_secs: u64 },
    Ready { credential: Version },
}

/// A sign-in taken from the list, so that nobody else finishes it meanwhile.
pub(super) struct Taken {
    id: String,
    pending: Pending,
    callback: Callback,
}

impl Taken {
    pub fn take(
        op: &Operator,
        headers: &HeaderMap,
        input: Finish,
        accepts: impl FnOnce(&Subject) -> bool,
    ) -> Result<Self, Failure> {
        let session = token(headers)?;
        let mut logins = op.logins.lock().map_err(|_| ManagementError::Unavailable)?;
        let login = logins
            .get(&input.session)
            .ok_or(ManagementError::NotFound)?;
        if login.session != session || login.expiry <= Instant::now() || !accepts(&login.subject) {
            return Err(ManagementError::NotFound.into());
        }
        let callback = login
            .login
            .callback(input.callback_url.as_deref())
            .map_err(|e| invalid("callback_url", e))?;
        let pending = logins
            .remove(&input.session)
            .ok_or(ManagementError::NotFound)?;
        Ok(Self {
            id: input.session,
            pending,
            callback,
        })
    }

    /// The material once the vendor hands it out, or how long to wait.
    pub async fn finish(
        mut self,
        op: &Operator,
        provider: &builtin::Provider,
    ) -> Result<Result<String, u64>, Failure> {
        let progress = provider
            .finish(&mut self.pending.login, self.callback)
            .await
            .map_err(|e| invalid("login", e))?;
        match progress {
            Progress::Pending(interval) => {
                op.logins
                    .lock()
                    .map_err(|_| ManagementError::Unavailable)?
                    .insert(self.id, self.pending);
                Ok(Err(interval))
            }
            Progress::Ready(material) => Ok(Ok(
                serde_json::to_string(&material).map_err(|_| ManagementError::Unavailable)?
            )),
        }
    }
}

async fn finish(
    State(op): State<Operator>,
    user: User,
    Path((name, id)): Path<(String, String)>,
    headers: HeaderMap,
    input: Body<Finish>,
) -> Reply<Finished> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let mut version = None;
    let taken = Taken::take(&op, &headers, body(input)?, |subject| match subject {
        Subject::Credential {
            profile,
            id: credential,
            expected,
        } => {
            version = *expected;
            *profile == name && *credential == id
        }
        Subject::Own { .. } => false,
    })?;
    let provider = op
        .channels
        .as_ref()
        .ok_or(ManagementError::Unavailable)?
        .account_provider(&op.manager.snapshot(), &name, &id)
        .await?;
    Ok(Json(match taken.finish(&op, &provider).await? {
        Err(interval_secs) => Finished::Pending { interval_secs },
        Ok(secret) => {
            let Json(credential) = put_secret(&op, id, &secret, version).await?;
            Finished::Ready { credential }
        }
    }))
}
