//! Wire adapters over the issuer. Consent routes require the operator.
use super::OAuth;
use crate::{AccessError, Authenticate};
use axum::{
    Json, Router,
    extract::{RawQuery, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpmux::{
    oauth::{
        AuthorizeError, AuthorizeQuery, ConsentDecision, DeviceCodeRequest, IntrospectRequest,
        IntrospectResponse, IssuerError, RevokeRequest, TokenRequest, decode_form,
    },
    store::identity::{Account, GrantSource},
};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub(super) fn router(oauth: OAuth) -> Router {
    let mut router = Router::new()
        .route("/v1/oauth/authorize", get(consent).post(decide))
        .route("/v1/oauth/device", get(device_consent).post(device_decide))
        .route("/v1/oauth/device/code", post(device_code))
        .route("/v1/oauth/token", post(token))
        .route("/v1/oauth/revoke", post(revoke))
        .route("/v1/oauth/introspect", post(introspect));
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-authorization-server/v1",
        "/v1/.well-known/oauth-authorization-server",
    ] {
        router = router.route(path, get(metadata));
    }
    router
        .route_layer(middleware::from_fn_with_state(oauth.clone(), prepare))
        .with_state(oauth)
}

async fn prepare(State(oauth): State<OAuth>, request: Request, next: Next) -> Response {
    if let Err(error) = oauth.register().await {
        return Failure::Issuer(error).into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

enum Failure {
    Issuer(IssuerError),
    Status(StatusCode),
}

impl From<IssuerError> for Failure {
    fn from(error: IssuerError) -> Self {
        Self::Issuer(error)
    }
}

impl From<AccessError> for Failure {
    fn from(error: AccessError) -> Self {
        Self::Status(match error {
            AccessError::Unauthenticated => StatusCode::UNAUTHORIZED,
            AccessError::Forbidden => StatusCode::FORBIDDEN,
            AccessError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        })
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Status(status) => status.into_response(),
            Self::Issuer(error) => {
                let status = StatusCode::from_u16(error.status_code())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut response = (status, Json(error.body())).into_response();
                if status == StatusCode::UNAUTHORIZED {
                    response
                        .headers_mut()
                        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic"));
                }
                response
            }
        }
    }
}

fn parameters<T: DeserializeOwned>(input: &str) -> Result<T, Failure> {
    decode_form(input).map_err(Failure::Issuer)
}

fn form<T: DeserializeOwned>(headers: &HeaderMap, body: &str) -> Result<T, Failure> {
    let form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| {
            value
                .trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        });
    if !form {
        return Err(IssuerError::invalid_request("expected a form body").into());
    }
    parameters(body)
}

fn authorization(headers: &HeaderMap) -> Result<Option<&str>, Failure> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value
            .to_str()
            .map(Some)
            .map_err(|_| IssuerError::invalid_client("invalid authorization").into()),
        _ => Err(IssuerError::invalid_request("repeated authorization").into()),
    }
}

/// The issuer verifies the client's credentials. This additionally keeps out
/// registrations that were removed from the configuration but remain stored.
fn presented(
    oauth: &OAuth,
    authorization: Option<&str>,
    client_id: Option<&str>,
) -> Result<(), Failure> {
    let Some(value) = authorization else {
        return configured(oauth, client_id.unwrap_or_default());
    };
    let id = value
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
        .and_then(|(_, encoded)| STANDARD.decode(encoded.trim()).ok())
        .and_then(|decoded| String::from_utf8(decoded).ok())
        .and_then(|decoded| {
            let id = decoded.split_once(':')?.0.replace('+', " ");
            Some(percent_decode_str(&id).decode_utf8().ok()?.into_owned())
        });
    configured(oauth, &id.unwrap_or_default())
}

async fn metadata(State(oauth): State<OAuth>) -> Response {
    let mut metadata = oauth.0.issuer.metadata();
    metadata.grant_types_supported = super::GRANTS.into();
    Json(metadata).into_response()
}

async fn token(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, Failure> {
    let request: TokenRequest = form(&headers, &body)?;
    let authorization = authorization(&headers)?;
    presented(&oauth, authorization, request.client_id.as_deref())?;
    let issued = oauth
        .0
        .issuer
        .token(authorization, &request, now_ms())
        .await?;
    Ok(Json(issued).into_response())
}

async fn device_code(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, Failure> {
    let request: DeviceCodeRequest = form(&headers, &body)?;
    let authorization = authorization(&headers)?;
    presented(&oauth, authorization, request.client_id.as_deref())?;
    let issued = oauth
        .0
        .issuer
        .device_code(authorization, &request, now_ms())
        .await?;
    Ok(Json(issued).into_response())
}

async fn revoke(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    body: String,
) -> Result<StatusCode, Failure> {
    let request: RevokeRequest = form(&headers, &body)?;
    let authorization = authorization(&headers)?;
    // Without credentials the issuer only lets a public client revoke its own
    // token, which is harmless even after that client was removed.
    if authorization.is_some() || request.client_id.is_some() {
        presented(&oauth, authorization, request.client_id.as_deref())?;
    }
    oauth.0.issuer.revoke(authorization, &request).await?;
    Ok(StatusCode::OK)
}

async fn introspect(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, Failure> {
    let request: IntrospectRequest = form(&headers, &body)?;
    let authorization = authorization(&headers)?;
    presented(&oauth, authorization, request.client_id.as_deref())?;
    let mut result = oauth
        .0
        .issuer
        .introspect(authorization, &request, now_ms())
        .await?;
    if result
        .client_id
        .as_ref()
        .is_some_and(|id| !oauth.0.ids.contains(id))
    {
        result = IntrospectResponse::default();
    }
    Ok(Json(result).into_response())
}

fn configured(oauth: &OAuth, client_id: &str) -> Result<(), Failure> {
    if !oauth.0.ids.contains(client_id) {
        return Err(IssuerError::invalid_client("unknown or disabled client").into());
    }
    Ok(())
}

async fn consent(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Response, Failure> {
    oauth.0.operator.authenticate(&headers).await?;
    let query: AuthorizeQuery = parameters(&query.unwrap_or_default())?;
    configured(&oauth, &query.client_id)?;
    let user = oauth.0.operator.user_id();
    match oauth.0.issuer.authorize_details(user, &query).await {
        Ok(details) => Ok(Json(details).into_response()),
        Err(AuthorizeError::Redirect(denied)) => {
            Ok(Json(json!({ "redirect_to": denied.location() })).into_response())
        }
        Err(AuthorizeError::Page(error)) => Err(error.into()),
    }
}

/// How the new grant is bound. Both may only narrow the user's access.
#[derive(Deserialize)]
struct Binding {
    decision: ConsentDecision,
    organization_id: Option<String>,
    key_id: Option<String>,
}

impl Binding {
    async fn bind(&self, oauth: &OAuth, source: GrantSource<'_>) -> Result<(), Failure> {
        let account = Account {
            user_id: oauth.0.operator.user_id().to_owned(),
            organization_id: self.organization_id.clone(),
        };
        oauth
            .0
            .manager
            .store()
            .bind_grant(source, &account, self.key_id.as_deref())
            .await
            .map_err(|_| {
                IssuerError::access_denied("the grant could not be bound to this account").into()
            })
    }
}

#[derive(Deserialize)]
struct Decide {
    /// The query string of the authorization request, as the client sent it.
    query: String,
    #[serde(flatten)]
    binding: Binding,
}

async fn decide(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    Json(body): Json<Decide>,
) -> Result<Response, Failure> {
    oauth.0.operator.authenticate(&headers).await?;
    let query: AuthorizeQuery = parameters(&body.query)?;
    configured(&oauth, &query.client_id)?;
    let user = oauth.0.operator.user_id();
    let outcome = oauth
        .0
        .issuer
        .authorize(user, &query, body.binding.decision, now_ms())
        .await?;
    if let Some(issued) = outcome.issued() {
        // The code leaves the gateway only once its grant has an account.
        body.binding
            .bind(&oauth, GrantSource::Secret(&issued.code))
            .await?;
    }
    Ok(Json(json!({ "redirect_to": outcome.location() })).into_response())
}

#[derive(Deserialize)]
struct UserCode {
    user_code: String,
}

async fn device_consent(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Response, Failure> {
    oauth.0.operator.authenticate(&headers).await?;
    let query: UserCode = parameters(&query.unwrap_or_default())?;
    let details = oauth
        .0
        .issuer
        .device_details(&query.user_code, now_ms())
        .await?;
    configured(&oauth, &details.client_id)?;
    Ok(Json(details).into_response())
}

#[derive(Deserialize)]
struct DeviceDecide {
    user_code: String,
    #[serde(flatten)]
    binding: Binding,
}

async fn device_decide(
    State(oauth): State<OAuth>,
    headers: HeaderMap,
    Json(body): Json<DeviceDecide>,
) -> Result<Response, Failure> {
    oauth.0.operator.authenticate(&headers).await?;
    let now = now_ms();
    let details = oauth.0.issuer.device_details(&body.user_code, now).await?;
    configured(&oauth, &details.client_id)?;
    let user = oauth.0.operator.user_id();
    let decided = oauth
        .0
        .issuer
        .device_decision(user, &body.user_code, body.binding.decision, now)
        .await?;
    if decided.approved {
        // Tokens redeemed from an unbound grant are refused by the engine.
        body.binding
            .bind(&oauth, GrantSource::UserCode(&body.user_code))
            .await?;
    }
    Ok(Json(decided).into_response())
}
