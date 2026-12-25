pub(super) mod channels;
mod facts;
mod models;
mod oauth;
mod profiles;
mod routing;
use super::{Operator, bearer, digest, status};
use crate::contract::{Created, routes};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, NoContent, Response},
};
use gpmux::{
    billing::policy::ManagementAction as Action,
    management::{
        ManagementError,
        accounts::{Publish, Session},
    },
    observability::{Body as LogBody, BodyInfo, Direction, Outcome, Record, Side},
    store::{
        LogAccess, LogQuery, UsageQuery, UsageRecord,
        ledger::{self, LedgerAccess, LedgerQuery, Unit},
        supply::{Cycle, LimitBlock, Reading},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::UNIX_EPOCH,
};

const MAX_PAGE: u64 = 500;

pub(super) fn routes(operator: Operator) -> Router {
    channels::routes()
        .merge(profiles::routes())
        .merge(models::routes())
        .merge(facts::routes())
        .merge(oauth::routes())
        .merge(routing::routes())
        .merge(operations())
        .with_state(operator)
}

#[cfg(feature = "ts")]
pub(super) fn describe_all(contract: &mut crate::contract::Contract) {
    describe(contract);
    channels::describe(contract);
    profiles::describe(contract);
    models::describe(contract);
    facts::describe(contract);
    oauth::describe(contract);
    routing::describe(contract);
}

routes! {
    fn operations() -> Router<Operator>;
    post "/admin/api/operator/logout" => logout;
    get "/admin/api/operator/users" => users;
    post "/admin/api/operator/users" => create_user;
    put "/admin/api/operator/users/{id}/password" => reset_password;
    get "/admin/api/operator/credentials" => credentials;
    post "/admin/api/operator/credentials" => create;
    put "/admin/api/operator/credentials/{id}" => rotate;
    delete "/admin/api/operator/credentials/{id}" => remove;
    put "/admin/api/operator/credentials/{id}/enabled" => enable_credential;
    put "/admin/api/operator/users/{id}/enabled" => enable_user;
    get "/admin/api/operator/upstreams" => upstreams;
    get "/admin/api/operator/cycles" => cycles;
    get "/admin/api/operator/logs" => logs;
    get "/admin/api/operator/logs/{id}" => log;
    get "/admin/api/operator/logs/{id}/bodies/{direction}" => log_body;
    get "/admin/api/operator/usage" => usage;
    get "/admin/api/operator/billing/pending" => pending;
}

struct Failure(ManagementError);

impl<E: Into<ManagementError>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self.0 {
            ManagementError::Forbidden => StatusCode::FORBIDDEN,
            ManagementError::NotFound => StatusCode::NOT_FOUND,
            ManagementError::Conflict { .. } => StatusCode::CONFLICT,
            ManagementError::InvalidField { .. } => StatusCode::BAD_REQUEST,
            ManagementError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        (status, Json(self.0)).into_response()
    }
}

type Reply<T> = Result<Json<T>, Failure>;
type Done = Result<NoContent, Failure>;
type User = Extension<Arc<Session>>;
type Body<T> = Result<Json<T>, JsonRejection>;

fn invalid(field: &str, reason: &str) -> Failure {
    Failure(ManagementError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    })
}

/// Parser messages can quote the input, which may hold a secret.
fn body<T>(body: Body<T>) -> Result<T, Failure> {
    body.map(|Json(value)| value)
        .map_err(|_| invalid("body", "expected a JSON object with the documented fields"))
}

async fn logout(
    State(operator): State<Operator>,
    headers: HeaderMap,
) -> Result<NoContent, Response> {
    let token = bearer(&headers).map_err(|error| status(error).into_response())?;
    match operator.sessions().remove(&digest(token)) {
        Some(_) => Ok(NoContent),
        None => Err(invalid("authorization", "not a session token").into_response()),
    }
}

/// Metadata only. No response carries a secret or its ciphertext.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct CredentialView {
    id: String,
    /// None if the configuration names a credential that is not stored.
    version: Option<i64>,
    enabled: bool,
    providers: Vec<String>,
}

async fn credentials(State(operator): State<Operator>, user: User) -> Reply<Vec<CredentialView>> {
    user.authorize(Action::ManageCredentials, None)?;
    let snapshot = operator.manager.snapshot();
    let stored = operator.manager.store().all_credential_versions().await?;
    // Every stored or configured ID with the providers that use it.
    let mut ids: BTreeMap<&str, Vec<String>> =
        stored.keys().map(|id| (id.as_str(), Vec::new())).collect();
    for provider in &snapshot.document.providers {
        for credential in &provider.credentials {
            let providers = ids.entry(&credential.id).or_default();
            providers.push(provider.id.clone());
        }
    }
    let views = ids.into_iter().map(|(id, providers)| CredentialView {
        id: id.into(),
        version: stored.get(id).copied(),
        enabled: !snapshot.accounting.credential_policy(id).disabled,
        providers,
    });
    Ok(Json(views.collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CreateCredential", optional_fields = nullable))]
struct Create {
    channel: Option<String>,
    id: String,
    secret: Option<String>,
    auth_kind: Option<String>,
    fields: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "RotateCredential", optional_fields = nullable))]
struct Rotate {
    channel: Option<String>,
    secret: Option<String>,
    auth_kind: Option<String>,
    fields: Option<BTreeMap<String, String>>,
    expected_version: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CredentialVersion"))]
struct Version {
    id: String,
    version: i64,
}

async fn current_version(operator: &Operator, id: &str) -> Result<Option<i64>, Failure> {
    let versions = operator.manager.store().credential_versions(&[id]).await?;
    Ok(versions.get(id).copied())
}

async fn put_secret(
    operator: &Operator,
    id: String,
    secret: &str,
    expected: Option<i64>,
) -> Result<Json<Version>, Failure> {
    if id.is_empty() {
        return Err(invalid("id", "must not be empty"));
    }
    if secret.is_empty() {
        return Err(invalid("secret", "must not be empty"));
    }
    match operator.credentials.put(&id, secret, expected).await {
        Ok(version) => Ok(Json(Version { id, version })),
        Err(_) => {
            let current = current_version(operator, &id).await?;
            Err(Failure(match (expected, current) {
                (Some(_), None) => ManagementError::NotFound,
                (expected, current) if expected != current => ManagementError::Conflict {
                    reason: "the credential exists or its version changed".into(),
                },
                _ => ManagementError::Unavailable,
            }))
        }
    }
}

async fn create(
    State(operator): State<Operator>,
    user: User,
    request: Body<Create>,
) -> Result<Created<Json<Version>>, Failure> {
    let request = body(request)?;
    user.authorize(Action::ManageCredentials, Some(&request.id))?;
    let secret = channels::import(
        request.channel,
        request.secret,
        request.auth_kind,
        request.fields,
    )?;
    let created = put_secret(&operator, request.id, &secret, None).await?;
    Ok(Created(created))
}

async fn rotate(
    State(operator): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<Rotate>,
) -> Reply<Version> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let request = body(request)?;
    let expected = Some(request.expected_version);
    let secret = channels::import(
        request.channel,
        request.secret,
        request.auth_kind,
        request.fields,
    )?;
    put_secret(&operator, id, &secret, expected).await
}

async fn remove(State(operator): State<Operator>, user: User, Path(id): Path<String>) -> Done {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    if !operator.manager.store().delete_credential(&id).await? {
        return Err(Failure(ManagementError::NotFound));
    }
    Ok(NoContent)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SetEnabled"))]
struct Enabled {
    enabled: bool,
}

/// Publishes a configuration revision that changes the credential's policy, so
/// it also takes `manage_configuration`.
async fn enable_credential(
    State(operator): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<Enabled>,
) -> Reply<Version> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let enabled = body(request)?.enabled;
    let version = current_version(&operator, &id)
        .await?
        .ok_or(ManagementError::NotFound)?;
    let snapshot = operator.manager.snapshot();
    let mut document = snapshot.document.clone();
    let policy = document
        .accounting
        .credentials
        .entry(id.clone())
        .or_default();
    policy.disabled = !enabled;
    user.publish(Publish {
        expected_revision: snapshot.revision,
        value: document,
        reason: format!(
            "{} credential {id}",
            if enabled { "enable" } else { "disable" }
        ),
    })
    .await?;
    Ok(Json(Version { id, version }))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct ConsoleUser {
    id: String,
    username: String,
    enabled: bool,
    has_password: bool,
    administrator: bool,
}

async fn users(State(op): State<Operator>, user: User) -> Reply<Vec<ConsoleUser>> {
    user.authorize(Action::ManageUsers, None)?;
    let users = op.manager.store().console_users().await?;
    Ok(Json(
        users
            .into_iter()
            .map(|(id, name, enabled, has_password)| ConsoleUser {
                administrator: id == op.user_id(),
                username: name.unwrap_or_else(|| id.clone()),
                id,
                enabled,
                has_password,
            })
            .collect(),
    ))
}

async fn password_hash(password: String) -> Result<String, Failure> {
    super::passwords::hash(password).await.map_err(|e| match e {
        StatusCode::BAD_REQUEST => invalid("password", "use 8 to 1024 characters"),
        _ => ManagementError::Unavailable.into(),
    })
}

async fn create_user(
    State(op): State<Operator>,
    user: User,
    request: Body<super::SignInPassword>,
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
    request: Body<super::passwords::Password>,
) -> Done {
    user.authorize(Action::ManageUsers, Some(&id))?;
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
    op.revoke(&id);
    Ok(NoContent)
}

async fn enable_user(
    State(operator): State<Operator>,
    user: User,
    Path(id): Path<String>,
    request: Body<Enabled>,
) -> Done {
    user.authorize(Action::ManageUsers, Some(&id))?;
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
        operator.revoke(&id);
    }
    Ok(NoContent)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct Upstream {
    credential_id: String,
    enabled: bool,
    /// Why the current secret stopped working for good.
    invalid: Option<String>,
    failures: Vec<FailureView>,
    limits: Vec<LimitView>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "UpstreamFailure"))]
struct FailureView {
    retry_at_ms: Option<i64>,
    operation: String,
    model: Option<String>,
    streak: i32,
    failed_at_ms: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "UpstreamLimit"))]
struct LimitView {
    /// The limit belongs to an account that credentials may share.
    shared: bool,
    reading: Reading,
    /// Set while the limit stops requests in its scope under the active policy.
    block: Option<LimitBlock>,
    conflict: bool,
    check_at_ms: Option<i64>,
}

async fn upstreams(State(operator): State<Operator>, user: User) -> Reply<Vec<Upstream>> {
    user.authorize(Action::ManageCredentials, None)?;
    let snapshot = operator.manager.snapshot();
    let providers = snapshot.document.providers.iter();
    let ids: BTreeSet<&str> = providers
        .flat_map(|p| p.credentials.iter().map(|c| c.id.as_str()))
        .collect();
    let ids: Vec<&str> = ids.into_iter().collect();
    let supply = operator.manager.store().supply(&ids).await?;
    let now_ms = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
    let views = ids.into_iter().filter_map(|id| {
        let state = supply.credentials.get(id)?;
        let policy = snapshot.accounting.credential_policy(id);
        let subjects = [
            (Some(&state.subject), false),
            (state.account.as_ref(), true),
        ];
        let limits = subjects
            .into_iter()
            .filter_map(|(subject, shared)| Some((supply.limits.get(subject?)?, shared)))
            .flat_map(|(limits, shared)| {
                limits.iter().map(move |limit| LimitView {
                    shared,
                    reading: limit.reading.clone(),
                    block: limit.reading.block(policy, now_ms),
                    conflict: limit.conflict,
                    check_at_ms: limit.check_at_ms,
                })
            });
        Some(Upstream {
            credential_id: id.into(),
            enabled: !policy.disabled,
            invalid: state.invalid.clone(),
            failures: state
                .failures
                .iter()
                .map(|failure| FailureView {
                    retry_at_ms: failure.retry_at(policy),
                    operation: failure.operation.clone(),
                    model: failure.model.clone(),
                    streak: failure.streak,
                    failed_at_ms: failure.failed_at_ms,
                })
                .collect(),
            limits: limits.collect(),
        })
    });
    Ok(Json(views.collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "CyclesPage", optional_fields = nullable))]
struct CyclesPage {
    credential_id: Option<String>,
    /// Start of the last cycle of the previous page.
    before_ms: Option<i64>,
    before_id: Option<String>,
    limit: Option<u64>,
}

async fn cycles(
    State(operator): State<Operator>,
    user: User,
    Query(page): Query<CyclesPage>,
) -> Reply<Vec<Cycle>> {
    let id = page.credential_id.as_deref();
    user.authorize(Action::ManageCredentials, id)?;
    user.authorize(Action::ViewCosts, None)?;
    let now_ms = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
    let before = before(page.before_ms, &page.before_id)?;
    let store = operator.manager.store();
    let limit = limit(page.limit).min(100);
    Ok(Json(store.supply_cycles(id, before, limit, now_ms).await?))
}

/// The keyset cursor of the previous page needs both of its parts.
fn before(at_ms: Option<i64>, id: &Option<String>) -> Result<Option<(i64, &str)>, Failure> {
    match (at_ms, id) {
        (Some(at_ms), Some(id)) => Ok(Some((at_ms, id))),
        (None, None) => Ok(None),
        _ => Err(invalid("before", "give both before_ms and before_id")),
    }
}

fn limit(limit: Option<u64>) -> u64 {
    limit.unwrap_or(100).clamp(1, MAX_PAGE)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LogFilter", optional_fields = nullable))]
struct Filter {
    side: Option<Side>,
    user_id: Option<String>,
    key_id: Option<String>,
    operation: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    credential_id: Option<String>,
    outcome: Option<Outcome>,
    status: Option<u16>,
    from_ms: Option<i64>,
    until_ms: Option<i64>,
    before_ms: Option<i64>,
    before_id: Option<String>,
    limit: Option<u64>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LogEntry"))]
struct LogView {
    record: Record,
    bodies: Vec<BodyInfo>,
}

async fn logs(
    State(operator): State<Operator>,
    user: User,
    Query(filter): Query<Filter>,
) -> Reply<Vec<LogView>> {
    user.authorize(Action::ViewLogs, None)?;
    let logs = operator.logs.as_ref().ok_or(ManagementError::Unavailable)?;
    let query = LogQuery {
        side: filter.side,
        user_id: filter.user_id.as_deref(),
        key_id: filter.key_id.as_deref(),
        operation: filter.operation.as_deref(),
        model: filter.model.as_deref(),
        provider: filter.provider.as_deref(),
        credential_id: filter.credential_id.as_deref(),
        outcome: filter.outcome,
        status: filter.status,
        from_ms: filter.from_ms,
        until_ms: filter.until_ms,
        before: before(filter.before_ms, &filter.before_id)?,
        limit: limit(filter.limit),
        ..Default::default()
    };
    let entries = logs.records(LogAccess::Admin, query).await?;
    let views = entries.into_iter().map(|entry| LogView {
        record: entry.record,
        bodies: entry.bodies,
    });
    Ok(Json(views.collect()))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LogDetail"))]
struct LogDetailView {
    record: Record,
    bodies: Vec<BodyInfo>,
    links: Vec<String>,
}

async fn log(
    State(operator): State<Operator>,
    user: User,
    Path(id): Path<String>,
) -> Reply<LogDetailView> {
    user.authorize(Action::ViewLogs, Some(&id))?;
    let logs = operator.logs.as_ref().ok_or(ManagementError::Unavailable)?;
    let detail = logs
        .record(LogAccess::Admin, &id)
        .await?
        .ok_or(ManagementError::NotFound)?;
    Ok(Json(LogDetailView {
        record: detail.record,
        bodies: detail.bodies,
        links: detail.links,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "BodyTurn"))]
struct Turn {
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    turn: u64,
}

/// Media items stay null.
async fn log_body(
    State(operator): State<Operator>,
    user: User,
    Path((id, direction)): Path<(String, Direction)>,
    Query(query): Query<Turn>,
) -> Reply<LogBody> {
    user.authorize(Action::ViewLogs, Some(&id))?;
    user.authorize(Action::ViewLogBodies, Some(&id))?;
    let logs = operator.logs.as_ref().ok_or(ManagementError::Unavailable)?;
    let found = logs
        .body(LogAccess::Admin, &id, direction, query.turn, false)
        .await?
        .ok_or(ManagementError::NotFound)?;
    Ok(Json(found))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
struct UsageFilter {
    upstream_id: Option<String>,
    downstream_id: Option<String>,
    tier: Option<String>,
    user_id: Option<String>,
    key_id: Option<String>,
    operation: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    credential_id: Option<String>,
    from_ms: Option<i64>,
    until_ms: Option<i64>,
    before_ms: Option<i64>,
    before_id: Option<String>,
    limit: Option<u64>,
}

async fn usage(
    State(operator): State<Operator>,
    user: User,
    Query(filter): Query<UsageFilter>,
) -> Reply<Vec<UsageRecord>> {
    let owner = user.usage_owner()?;
    let query = UsageQuery {
        upstream_id: filter.upstream_id.as_deref(),
        downstream_id: filter.downstream_id.as_deref(),
        tier: filter.tier.as_deref(),
        user_id: owner.or(filter.user_id.as_deref()),
        scope: if owner.is_some() {
            gpmux::store::UsageScope::Personal
        } else {
            gpmux::store::UsageScope::All
        },
        key_id: filter.key_id.as_deref(),
        operation: filter.operation.as_deref(),
        model: filter.model.as_deref(),
        provider: filter.provider.as_deref(),
        credential_id: filter.credential_id.as_deref(),
        from_ms: filter.from_ms,
        until_ms: filter.until_ms,
        before: before(filter.before_ms, &filter.before_id)?,
        limit: limit(filter.limit),
        ..Default::default()
    };
    let mut records = operator.manager.store().usage(query).await?;
    if user.authorize(Action::ViewCosts, None).is_err() {
        for record in &mut records {
            record.usage.reported.clear();
        }
    }
    Ok(Json(records))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "PendingFilter", optional_fields = nullable))]
struct Pending {
    side: Option<ledger::Side>,
    state: Option<ledger::State>,
    before_ms: Option<i64>,
    before_id: Option<String>,
    limit: Option<u64>,
}

/// Units without a final amount. Reading them changes nothing.
async fn pending(
    State(operator): State<Operator>,
    user: User,
    Query(filter): Query<Pending>,
) -> Reply<Vec<Unit>> {
    let side = filter.side.unwrap_or_default();
    let action = match side {
        ledger::Side::Sale => Action::ViewBilling,
        ledger::Side::Cost => Action::ViewCosts,
    };
    user.authorize(action, None)?;
    let state = filter.state.unwrap_or(ledger::State::Unknown);
    if !matches!(
        state,
        ledger::State::Open | ledger::State::Sent | ledger::State::Unknown
    ) {
        return Err(invalid("state", "expected open, sent or unknown"));
    }
    let query = LedgerQuery {
        side,
        state: Some(state),
        ..Default::default()
    };
    let cursor = before(filter.before_ms, &filter.before_id)?;
    let units = operator
        .manager
        .store()
        .ledger_units(LedgerAccess::Operator, &query, cursor, limit(filter.limit))
        .await?;
    Ok(Json(units))
}
