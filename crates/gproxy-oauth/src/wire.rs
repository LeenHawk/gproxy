//! RFC field names use snake case. Token lifetimes and polling intervals are seconds.
use crate::{IssuerError, IssuerErrorCode, Result};
use jsonwebtoken::Algorithm;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IntoDeserializer, value::Error as ValueError},
};
use serde_json::{Map, Value};
use std::{fmt, str::FromStr};

const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Prints only the listed fields, so that secrets stay out of logs.
macro_rules! redacted_debug {
    ($($type:ident { $($field:ident),* })*) => {$(
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($type))
                    $(.field(stringify!($field), &self.$field))*
                    .finish_non_exhaustive()
            }
        }
    )*};
}

redacted_debug! {
    AuthorizationIssued { redirect_uri }
    TokenRequest { grant_type, client_id, redirect_uri, subject_token_type, scope, resource }
    TokenResponse { token_type, expires_in, issued_token_type, scope }
    DeviceCodeRequest { client_id, scope, resource }
    DeviceCodeResponse { verification_uri, expires_in, interval }
    RevokeRequest { token_type_hint, client_id }
    IntrospectRequest { token_type_hint, client_id }
    RegistrationResponse { client_id, client_name, redirect_uris, grant_types, scope }
}

pub const TOKEN_TYPE: &str = "Bearer";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantType {
    AuthorizationCode,
    RefreshToken,
    ClientCredentials,
    #[serde(rename = "urn:ietf:params:oauth:grant-type:device_code")]
    DeviceCode,
    #[serde(rename = "urn:ietf:params:oauth:grant-type:jwt-bearer")]
    JwtBearer,
    #[serde(rename = "urn:ietf:params:oauth:grant-type:token-exchange")]
    TokenExchange,
}

impl FromStr for GrantType {
    type Err = IssuerError;

    fn from_str(value: &str) -> Result<Self> {
        Self::deserialize(IntoDeserializer::<ValueError>::into_deserializer(value))
            .map_err(|_| IssuerError::unsupported_grant_type("unsupported grant_type"))
    }
}

/// Decode a query string or form body into one of the request types. Only
/// `resource` may repeat. Empty parameters count as omitted.
pub fn decode_form<T: DeserializeOwned>(input: &str) -> Result<T> {
    let mut fields = Map::new();
    let mut resources = Vec::new();
    for (name, value) in url::form_urlencoded::parse(input.as_bytes()) {
        if value.is_empty() {
            continue;
        }
        let value = Value::String(value.into_owned());
        if name == "resource" {
            resources.push(value);
        } else if fields.insert(name.into_owned(), value).is_some() {
            return Err(IssuerError::invalid_request("duplicate parameter"));
        }
    }
    fields.insert("resource".into(), resources.into());
    serde_json::from_value(fields.into())
        .map_err(|_| IssuerError::invalid_request("malformed parameters"))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct AuthorizeQuery {
    pub response_type: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub scope: String,
    pub state: Option<String>,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub resource: Vec<String>,
    pub nonce: Option<String>,
    /// The host applies this to its sign-in and consent pages.
    pub prompt: Option<String>,
    pub max_age: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthorizeDetails {
    pub max_age: Option<u64>,
    pub client_id: String,
    pub client_name: String,
    pub scopes: Vec<String>,
    pub resources: Vec<String>,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub user_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentDecision {
    Approve,
    Deny,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum AuthorizeOutcome {
    Issued(AuthorizationIssued),
    Denied(AuthorizationDenied),
}

impl AuthorizeOutcome {
    pub fn location(&self) -> String {
        match self {
            Self::Issued(issued) => issued.location(),
            Self::Denied(denied) => denied.location(),
        }
    }

    pub fn issued(&self) -> Option<&AuthorizationIssued> {
        match self {
            Self::Issued(issued) => Some(issued),
            Self::Denied(_) => None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AuthorizationIssued {
    pub code: String,
    pub redirect_uri: String,
    pub state: Option<String>,
}

impl AuthorizationIssued {
    pub fn location(&self) -> String {
        let mut parameters = vec![("code", self.code.as_str())];
        if let Some(state) = &self.state {
            parameters.push(("state", state));
        }
        redirect(&self.redirect_uri, &parameters)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthorizationDenied {
    pub redirect_uri: String,
    pub state: Option<String>,
    pub error: IssuerErrorCode,
    pub error_description: String,
}

impl AuthorizationDenied {
    /// Only for a request accepted by [`Issuer::authorize_details`](crate::Issuer::authorize_details),
    /// which verifies the redirect URI.
    pub fn new(q: &AuthorizeQuery, error: IssuerErrorCode, description: impl Into<String>) -> Self {
        Self {
            redirect_uri: q.redirect_uri.clone(),
            state: q.state.clone(),
            error,
            error_description: description.into(),
        }
    }

    pub fn location(&self) -> String {
        let mut parameters = vec![
            ("error", self.error.as_str()),
            ("error_description", self.error_description.as_str()),
        ];
        if let Some(state) = &self.state {
            parameters.push(("state", state));
        }
        redirect(&self.redirect_uri, &parameters)
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct TokenRequest {
    pub grant_type: String,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    pub device_code: Option<String>,
    pub assertion: Option<String>,
    pub subject_token: Option<String>,
    pub subject_token_type: Option<String>,
    pub requested_token_type: Option<String>,
    pub actor_token: Option<String>,
    pub actor_token_type: Option<String>,
    pub audience: Option<String>,
    pub scope: String,
    pub resource: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued_token_type: Option<String>,
    pub scope: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct DeviceCodeRequest {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub scope: String,
    pub resource: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: i64,
    pub interval: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceDetails {
    pub client_id: String,
    pub client_name: String,
    pub user_code: String,
    pub scopes: Vec<String>,
    pub resources: Vec<String>,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceDecided {
    pub user_code: String,
    pub approved: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct RevokeRequest {
    pub token: String,
    pub token_type_hint: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct IntrospectRequest {
    pub token: String,
    pub token_type_hint: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

/// The client that obtained a token by token exchange.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Actor {
    pub sub: String,
}

/// An inactive response carries no other field. `sub` is absent when a client
/// acts on its own behalf.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IntrospectResponse {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iss: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act: Option<Actor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aud: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exp: Option<i64>,
}

/// Unsupported RFC 7591 metadata is ignored and absent from the response.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct RegistrationRequest {
    pub redirect_uris: Vec<String>,
    pub token_endpoint_auth_method: Option<String>,
    pub grant_types: Vec<String>,
    pub response_types: Vec<String>,
    pub client_name: Option<String>,
    pub scope: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RegistrationResponse {
    pub client_id: String,
    pub client_id_issued_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// Zero means that the secret does not expire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret_expires_at: Option<i64>,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub token_endpoint_auth_method: String,
    pub grant_types: Vec<GrantType>,
    pub response_types: Vec<String>,
    pub scope: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthorizationServerMetadata {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub device_authorization_endpoint: String,
    pub revocation_endpoint: String,
    pub introspection_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_endpoint: Option<String>,
    pub response_types_supported: Vec<String>,
    pub grant_types_supported: Vec<GrantType>,
    pub code_challenge_methods_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
    pub revocation_endpoint_auth_methods_supported: Vec<String>,
    pub introspection_endpoint_auth_methods_supported: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenIdConfiguration {
    #[serde(flatten)]
    pub oauth: AuthorizationServerMetadata,
    pub jwks_uri: String,
    pub userinfo_endpoint: String,
    pub scopes_supported: Vec<String>,
    pub subject_types_supported: Vec<String>,
    pub id_token_signing_alg_values_supported: Vec<Algorithm>,
    pub claims_supported: Vec<String>,
    pub request_parameter_supported: bool,
    pub request_uri_parameter_supported: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserInfo {
    pub sub: String,
    /// Further claims, added by the host according to `scopes`.
    #[serde(flatten)]
    pub claims: Map<String, Value>,
    /// Scopes of the presented token. Not part of the response body.
    #[serde(skip)]
    pub scopes: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OAuthErrorBody {
    pub error: String,
    pub error_description: String,
}

fn redirect(base: &str, parameters: &[(&str, &str)]) -> String {
    let mut out = base.to_owned();
    let mut separator = if base.contains('?') { '&' } else { '?' };
    for (name, value) in parameters {
        out.push(separator);
        out.push_str(name);
        out.push('=');
        out.extend(utf8_percent_encode(value, UNRESERVED));
        separator = '&';
    }
    out
}
