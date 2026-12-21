//! OIDC discovery for the issuers credentials publish.
//!
//! A credential kind that acts as its own identity provider (the `claudeapi`
//! channel's `federation` credential) records an issuer and its public keys
//! in the credential's metadata, under
//! [`PUBLISHED_ISSUER_KEY`](gproxy_upstream::PUBLISHED_ISSUER_KEY). When that
//! issuer is `{origin}/federation/{id}` and `{origin}` is this instance, a
//! verifier can fetch the keys instead of having them pasted:
//!
//! | Method | Path | Answer |
//! |---|---|---|
//! | `GET` | `/federation/{id}/.well-known/openid-configuration` | the discovery document |
//! | `GET` | `/federation/{id}/.well-known/jwks.json` | `{"keys": [...]}` |
//!
//! Both are unauthenticated, as a verifier has nothing to authenticate with,
//! and both answer **only from public metadata**: the secret is never opened
//! here. The document has the fields a Kubernetes service-account issuer
//! publishes, which is the smallest set verifiers of workload tokens accept.
//!
//! # Which issuers are answered
//!
//! An entry is served when its stored `issuer` string equals the URL it is
//! asked at, taken two ways: under the public base URL in effect
//! ([`App::public_base_url`](gproxy_app::App::public_base_url)), and under
//! the origin the request itself reached (`Host`, with the scheme
//! [`policy::client_scheme`](crate::policy::client_scheme) trusted, as the
//! OAuth issuer does without a public base URL). The second keeps an issuer
//! minted under an earlier public base URL answering while that hostname
//! still routes here. The document's `issuer` is always the stored string, so
//! a request that reached this instance under some other name gets a 404, not
//! a document about a different issuer.

use axum::{
    extract::{Path, Request, State},
    response::{IntoResponse, Response},
};
use gproxy_app::AppError;
use gproxy_seaorm::BatchConnectionTrait;
use gproxy_upstream::{PUBLISHED_ISSUER_KEY, PUBLISHED_ISSUER_PATH};
use http::{HeaderValue, header};
use serde_json::{Value, json};

use crate::{HostState, error::ErrorResponse, policy};

const DISCOVERY: &str = "/.well-known/openid-configuration";
const JWKS: &str = "/.well-known/jwks.json";
/// A verifier caches the keys itself; this only bounds what a shared cache in
/// front of the instance may add to that.
const CACHE_CONTROL: &str = "public, max-age=60";

/// `/federation/{id}/.well-known/openid-configuration`, for the router.
pub fn discovery_route() -> String {
    format!("{PUBLISHED_ISSUER_PATH}/{{id}}{DISCOVERY}")
}

/// `/federation/{id}/.well-known/jwks.json`, for the router.
pub fn jwks_route() -> String {
    format!("{PUBLISHED_ISSUER_PATH}/{{id}}{JWKS}")
}

pub async fn discovery<C>(
    State(state): State<HostState<C>>,
    Path(id): Path<String>,
    request: Request,
) -> Response
where
    C: BatchConnectionTrait + Send + Sync + 'static,
{
    match published(&state, &id, &request) {
        Some(entry) => {
            let issuer = entry
                .get("issuer")
                .and_then(Value::as_str)
                .unwrap_or_default();
            answer(&json!({
                "issuer": issuer,
                "jwks_uri": format!("{issuer}{JWKS}"),
                "response_types_supported": ["id_token"],
                "subject_types_supported": ["public"],
                "id_token_signing_alg_values_supported": ["ES256"],
            }))
        }
        None => not_found(&id),
    }
}

pub async fn jwks<C>(
    State(state): State<HostState<C>>,
    Path(id): Path<String>,
    request: Request,
) -> Response
where
    C: BatchConnectionTrait + Send + Sync + 'static,
{
    match published(&state, &id, &request) {
        Some(entry) => answer(&json!({ "keys": public_keys(&entry) })),
        None => not_found(&id),
    }
}

/// The published entry whose issuer is `{origin}/federation/{id}`, read from
/// the live credential snapshot: no database read, so an unauthenticated
/// caller cannot turn these routes into load on it.
fn published<C>(state: &HostState<C>, id: &str, request: &Request) -> Option<Value>
where
    C: BatchConnectionTrait + Send + Sync + 'static,
{
    if id.is_empty() {
        return None;
    }
    let mut issuers = Vec::with_capacity(2);
    if let Some(base) = state.app().public_base_url() {
        issuers.push(format!("{base}{PUBLISHED_ISSUER_PATH}/{id}"));
    }
    if let Some(authority) = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let lists = state.policy_lists();
        let scheme = policy::client_scheme(
            crate::peer_ip(request),
            request.headers(),
            &lists.trusted_proxies,
        );
        issuers.push(format!(
            "{scheme}://{authority}{PUBLISHED_ISSUER_PATH}/{id}"
        ));
    }
    let snapshot = state.app().gproxy().core().snapshot();
    snapshot.credentials.values().find_map(|credential| {
        let version = credential.state.load();
        let entry = version.metadata.get(PUBLISHED_ISSUER_KEY)?;
        let issuer = entry.get("issuer").and_then(Value::as_str)?;
        issuers
            .iter()
            .any(|candidate| candidate == issuer)
            .then(|| entry.clone())
    })
}

/// The entry's keys with nothing but the public members of a JWK. The
/// metadata is public already; this is the second lock on the one rule these
/// routes have, that a private parameter (`d` and the RSA ones) never leaves.
fn public_keys(entry: &Value) -> Vec<Value> {
    const PUBLIC: &[&str] = &["kty", "crv", "x", "y", "n", "e", "kid", "alg", "use"];
    let listed = match entry.get("jwks").and_then(Value::as_array) {
        Some(keys) => keys.clone(),
        // An entry written before the list existed names its one key.
        None => entry.get("jwk").cloned().into_iter().collect(),
    };
    listed
        .iter()
        .filter_map(Value::as_object)
        .map(|key| {
            Value::Object(
                key.iter()
                    .filter(|(name, _)| PUBLIC.contains(&name.as_str()))
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            )
        })
        .collect()
}

fn answer(body: &Value) -> Response {
    let mut response = crate::error::ok_json(body);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    response
}

fn not_found(id: &str) -> Response {
    ErrorResponse(AppError::not_found("issuer", id)).into_response()
}
