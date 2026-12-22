//! Claude subscription accounts, spoken to as the Claude Code CLI.
//!
//! Every renewal replaces the refresh token, so a renewal that is not stored
//! kills the account. That is why `Auth::renew` returns the secret instead of
//! using it.

use crate::{
    Account, Auth, AuthError, BoxFuture, CallContext, Channel, ChannelError, Descriptor,
    HttpClient, Renewed,
};
use bytes::Bytes;
use gpmux_protocol::{Body, Dialect, Operation, WireRequest};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};

pub struct ClaudeCode;

const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const SCOPE: &str = "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
const RENEW_BEFORE_MS: i64 = 300_000;

static DESCRIPTOR: Descriptor = Descriptor {
    id: "claudecode",
    name: "Claude Code",
    base_url: "https://api.anthropic.com",
    config: &[],
    emulation: Some("claude-code"),
};

impl Channel for ClaudeCode {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    fn dialects(&self, _: Operation, _: Option<&str>) -> &'static [Dialect] {
        &[Dialect::Claude]
    }

    fn prepare(
        &self,
        context: &CallContext<'_>,
        request: WireRequest,
    ) -> Result<http::Request<Body>, ChannelError> {
        let token = context
            .account
            .secret
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| ChannelError::Credential("access_token is missing".into()))?;
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                ChannelError::Credential("access_token is not a header value".into())
            })?,
        );
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        if let Some(session) = context
            .session
            .and_then(|id| HeaderValue::from_str(id).ok())
        {
            headers.insert("x-claude-code-session-id", session);
        }
        // Step 3, from v4: the CLI's beta list, user agent and stainless
        // headers, `beta=true`, and the body hygiene.
        let base = context.account.base_url.or(Some(DESCRIPTOR.base_url));
        let account = Account {
            base_url: base,
            ..context.account
        };
        super::openai::build(
            &CallContext {
                account,
                ..*context
            },
            request,
            headers,
        )
    }

    fn auth(&self) -> Option<&dyn Auth> {
        Some(self)
    }
}

impl Auth for ClaudeCode {
    fn due(&self, account: &Account<'_>, now_ms: i64) -> bool {
        account.secret.get("refresh_token").is_some()
            && account
                .expires_at_ms
                .is_some_and(|expires| expires <= now_ms.saturating_add(RENEW_BEFORE_MS))
    }

    fn renew<'a>(
        &'a self,
        account: Account<'a>,
        client: &'a dyn HttpClient,
    ) -> BoxFuture<'a, Result<Renewed, AuthError>> {
        Box::pin(async move {
            let refresh_token = account
                .secret
                .get("refresh_token")
                .and_then(Value::as_str)
                .ok_or_else(|| ChannelError::Credential("refresh_token is missing".into()))?;
            // Step 3: the CLI sends these keys in this order; `json!` sorts them.
            let body = json!({
                "grant_type": "refresh_token",
                "refresh_token": refresh_token,
                "client_id": CLIENT_ID,
                "scope": SCOPE,
            });
            let request = http::Request::post(TOKEN_URL)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::Bytes(Bytes::from(body.to_string())))
                .map_err(|error| ChannelError::Config(error.to_string()))?;
            let response = client
                .send(request)
                .await
                .map_err(ChannelError::Transport)?;
            let Body::Bytes(bytes) = response.body else {
                // Step 3: a shared bounded reader for streamed bodies.
                return Err(ChannelError::Response("token response was streamed".into()).into());
            };
            if !response.status.is_success() {
                return Err(rejection(response.status, &bytes));
            }
            // Step 3: compute the expiry and carry over the account fields.
            let secret = serde_json::from_slice(&bytes)
                .map_err(|error| ChannelError::Response(error.to_string()))?;
            Ok(Renewed {
                secret,
                expires_at_ms: None,
            })
        })
    }
}

/// `invalid_grant` is final, except for a suspended account: its refresh token
/// works again if the suspension is lifted.
fn rejection(status: StatusCode, body: &[u8]) -> AuthError {
    let error: Value = serde_json::from_slice(body).unwrap_or_default();
    let code = error.get("error").and_then(Value::as_str);
    let on_hold = error.get("error_description").and_then(Value::as_str) == Some("account_on_hold");
    match code {
        Some(code @ ("invalid_grant" | "access_denied")) if on_hold || code == "invalid_grant" => {
            AuthError::Rejected {
                reason: if on_hold { "account_on_hold" } else { code }.into(),
                permanent: !on_hold,
            }
        }
        _ => ChannelError::Response(format!("token endpoint answered {status}")).into(),
    }
}
