//! The Google login and token refresh, wired to Antigravity's own client.
//!
//! Everything here is what the Antigravity CLI does for a consumer Google
//! account: golang.org/x/oauth2 for the login and refresh, then its Code
//! Assist client for the setup calls. The login, the exchange and the
//! onboarding were captured offline from CLI 1.5.20, the last release whose
//! "Continue with Google" signs in this way; the refresh and
//! `loadCodeAssist` also from CLI 1.6.4 (2026-12-28), which keeps using such
//! a login under `auth_method=consumer`. A new login in 1.5.30 and later
//! goes through another client and the `flexible-api` scope; it is not
//! reproduced here, and its refresh tokens belong to that other client.
//!
//! `authorize` builds the consent URL for the host's `state` and PKCE
//! challenge; `exchange` turns the code
//! into tokens and then learns the Cloud project and the tier, which travel
//! back in `provider_fields` for the host to persist. As in CPA's management
//! login (`samples/CLIProxyAPI/internal/api/handlers/management/auth_files_provider_oauth.go`),
//! project discovery is best effort: an account's service eligibility must
//! not prevent saving its OAuth tokens. `refresh` renews the access token,
//! carries the discovered
//! facts forward, and completes a discovery that the login could not finish
//! (v3 `antigravity/{login,auth}.rs`, `shared/{google_login,google_oauth}.rs`).

use super::{
    Antigravity, AntigravityConfig, DEFAULT_CLIENT_ID, DEFAULT_CLIENT_SECRET, DEFAULT_REDIRECT_URI,
    DEFAULT_TOKEN_URL, OAUTH_SCOPE, USER_AGENT, base_url,
};
use crate::channels::shared::code_assist::google::{
    self, GO_USER_AGENT, GoogleTool, Onboarding, ToolHttp,
};
use gproxy_protocol::capability::CapabilityFuture;
use gproxy_upstream::{
    AuthorizationCode, AuthorizationRequest, AuthorizationStart, CredentialRefresh,
    CredentialUpdate, LoginContext, OAuthAuthorizationCode, OAuthCredential, RefreshContext,
    UpstreamError, UpstreamFuture,
};
use serde_json::Value;
use std::time::Duration;

/// `ClientMetadata` for `loadCodeAssist`/`onboardUser`, all the CLI sends.
fn metadata(_project: Option<&str>) -> String {
    r#"{"ideType":"ANTIGRAVITY"}"#.to_owned()
}

/// CPA's fallback when neither a default allowed tier nor a current tier exists.
const FREE_TIER: &str = "free-tier";

/// CPA `internal/auth/antigravity/auth.go::defaultAntigravityTierID`:
/// try the default allowed tier, then the current tier, then `free-tier`.
/// Ineligibility messages are not a local gate; let `onboardUser` decide.
fn onboarding(loaded: &Value, _hint: Option<&str>) -> Result<Onboarding, UpstreamError> {
    let tier = google::default_tier(loaded)
        .map(str::trim)
        .filter(|tier| !tier.is_empty())
        .or_else(|| {
            loaded
                .pointer("/currentTier/id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|tier| !tier.is_empty())
        })
        .unwrap_or(FREE_TIER);
    Ok(Onboarding::Tier(tier.to_owned()))
}

fn tool(config: &AntigravityConfig) -> GoogleTool<'_> {
    GoogleTool {
        client_id: DEFAULT_CLIENT_ID,
        client_secret: DEFAULT_CLIENT_SECRET,
        token_url: non_empty(&config.token_url, DEFAULT_TOKEN_URL),
        redirect_uri: DEFAULT_REDIRECT_URI,
        scope: OAUTH_SCOPE,
        // `oauth2.Config.AuthCodeURL`, whose `url.Values` sorts the keys.
        authorize_params: &[
            "access_type",
            "client_id",
            "code_challenge",
            "code_challenge_method",
            "prompt",
            "redirect_uri",
            "response_type",
            "scope",
            "state",
        ],
        http: ToolHttp::Go,
        userinfo_headers: &[("user-agent", GO_USER_AGENT)],
        onboarding,
        require_project: false,
        // Captured: one poll of the onboarding operation a second.
        onboard_poll: Duration::from_secs(1),
        user_agent: USER_AGENT,
        metadata,
    }
}

fn non_empty<'a>(configured: &'a str, default: &'a str) -> &'a str {
    match configured.trim() {
        "" => default,
        value => value,
    }
}

impl OAuthAuthorizationCode for Antigravity {
    fn authorize<'a>(
        &'a self,
        context: LoginContext<'a>,
        request: AuthorizationRequest<'a>,
    ) -> UpstreamFuture<'a, AuthorizationStart> {
        Box::pin(async move {
            let config = AntigravityConfig::from_view(context.provider)?;
            Ok(google::authorize(
                &tool(&config),
                &config.authorize_url,
                request,
            ))
        })
    }

    fn exchange<'a>(
        &'a self,
        context: LoginContext<'a>,
        grant: AuthorizationCode<'a>,
    ) -> UpstreamFuture<'a, OAuthCredential> {
        Box::pin(async move {
            let config = AntigravityConfig::from_view(context.provider)?;
            google::exchange(
                context.client,
                &tool(&config),
                &base_url(context.provider),
                grant.code,
                grant.redirect_uri,
                grant.code_verifier,
                None,
            )
            .await
        })
    }
}

impl CredentialRefresh for Antigravity {
    fn refresh<'a>(
        &'a self,
        context: RefreshContext<'a>,
    ) -> CapabilityFuture<'a, Result<CredentialUpdate, UpstreamError>> {
        Box::pin(async move {
            let config = AntigravityConfig::from_view(context.provider)?;
            google::refresh(
                context.client,
                &tool(&config),
                &base_url(context.provider),
                context.credential.secret,
                None,
            )
            .await
        })
    }
}
