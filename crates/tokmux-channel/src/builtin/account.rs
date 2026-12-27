//! The host owns each pending login and stores only a completed credential.
use super::{Material, Provider};
use gproxy_upstream::{
    AuthorizationCode, AuthorizationRequest, AuthorizationStart, DeviceAuthorization, DevicePoll,
    LoginContext, LoginMode, login,
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub enum LoginRequest {
    AuthorizationCode {
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional = nullable))]
        redirect_uri: String,
        variant: Option<String>,
    },
    DeviceCode {
        variant: Option<String>,
    },
}

enum Flow {
    Browser {
        verifier: String,
        start: AuthorizationStart,
    },
    Device {
        auth: DeviceAuthorization,
        next: Instant,
    },
}

pub struct Login {
    channel: &'static str,
    flow: Flow,
    variant: Option<String>,
    state: String,
}

/// A failed local validation must leave the pending login usable. Once a
/// checked code is sent to the token endpoint it cannot be replayed.
pub struct Callback(Option<String>);

impl Login {
    pub fn callback(&self, raw: Option<&str>) -> Result<Callback, &'static str> {
        let Flow::Browser { start, .. } = &self.flow else {
            return Ok(Callback(None));
        };
        let value = raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing authorization result")?;
        // Trae needs the complete callback to select the region. Validate
        // locally so malformed input does not consume a pending login.
        if self.channel == "trae" {
            let url = url::Url::parse(value).map_err(|_| "invalid authorization callback")?;
            let params: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
            if params.get("state").map(|v| v.as_ref()) != Some(&self.state) {
                return Err("authorization state mismatch");
            }
            let info: serde_json::Value =
                serde_json::from_str(params.get("authCodeInfo").ok_or("missing authCodeInfo")?)
                    .map_err(|_| "invalid authCodeInfo")?;
            if info["AuthCode"].as_str().is_none_or(str::is_empty) {
                return Err("missing authorization code");
            }
            return Ok(Callback(Some(value.into())));
        }
        // Only these two providers complete in the same browser page. Their
        // manual code is submitted with the requester's own pending session.
        if manual(self.channel, &start.redirect_uri)
            && !value.contains("://")
            && !value.contains(|c: char| c.is_whitespace() || "?&#".contains(c))
        {
            return Ok(Callback(Some(value.into())));
        }
        let (code, state) = login::authorization_code(raw, None, None)
            .map_err(|_| "invalid authorization callback")?;
        if state.as_deref() != Some(self.state.as_str()) {
            return Err("authorization state mismatch");
        }
        Ok(Callback(Some(code)))
    }
}

fn manual(channel: &str, redirect: &str) -> bool {
    matches!(channel, "commandcode" | "devin") && redirect.is_empty()
}

#[derive(Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Challenge {
    AuthorizationCode {
        authorize_url: String,
        manual: bool,
        redirect_uri: String,
    },
    DeviceCode {
        user_code: String,
        verification_uri: String,
        verification_uri_complete: Option<String>,
        interval_secs: u64,
        expires_at_ms: Option<i64>,
    },
}

pub enum Progress {
    Pending(u64),
    Ready(Material),
}

impl Provider {
    fn login_context<'a>(&'a self, variant: Option<&'a str>) -> LoginContext<'a> {
        LoginContext {
            provider: self.view(),
            client: self.client.as_ref(),
            variant,
        }
    }

    pub async fn login(&self, input: LoginRequest) -> Result<(Login, Challenge), &'static str> {
        let (mode, variant) = match &input {
            LoginRequest::AuthorizationCode { variant, .. } => {
                (LoginMode::AuthorizationCode, variant.clone())
            }
            LoginRequest::DeviceCode { variant } => (LoginMode::DeviceCode, variant.clone()),
        };
        if let Some(id) = &variant
            && !self
                .channel
                .login_variants()
                .iter()
                .any(|v| v.mode == mode && v.id == id)
        {
            return Err("unknown login variant");
        }
        let state = login::pkce(32)
            .map_err(|_| "cannot create login state")?
            .verifier;
        let context = self.login_context(variant.as_deref());
        let (flow, challenge) = match input {
            LoginRequest::AuthorizationCode { redirect_uri, .. } => {
                let oauth = self
                    .channel
                    .oauth_authorization_code()
                    .ok_or("authorization code not supported")?;
                let keys = login::pkce(oauth.pkce_verifier_bytes())
                    .map_err(|_| "cannot create verifier")?;
                let start = oauth
                    .authorize(
                        context,
                        AuthorizationRequest {
                            redirect_uri: &redirect_uri,
                            state: &state,
                            code_challenge: &keys.challenge,
                        },
                    )
                    .await
                    .map_err(|_| "authorization failed")?;
                let challenge = Challenge::AuthorizationCode {
                    authorize_url: start.authorize_url.clone(),
                    manual: manual(self.channel.id(), &start.redirect_uri),
                    redirect_uri: start.redirect_uri.clone(),
                };
                (
                    Flow::Browser {
                        verifier: keys.verifier,
                        start,
                    },
                    challenge,
                )
            }
            LoginRequest::DeviceCode { .. } => {
                let oauth = self
                    .channel
                    .oauth_device_code()
                    .ok_or("device code not supported")?;
                let auth = oauth
                    .start(context)
                    .await
                    .map_err(|_| "device login failed")?;
                let challenge = Challenge::DeviceCode {
                    user_code: auth.user_code.clone(),
                    verification_uri: auth.verification_uri.clone(),
                    verification_uri_complete: auth.verification_uri_complete.clone(),
                    interval_secs: auth.interval_secs,
                    expires_at_ms: auth.expires_at_ms,
                };
                let next = poll_time(auth.interval_secs)?;
                (Flow::Device { auth, next }, challenge)
            }
        };
        Ok((
            Login {
                channel: self.channel.id(),
                flow,
                variant,
                state,
            },
            challenge,
        ))
    }

    pub async fn finish(
        &self,
        login: &mut Login,
        callback: Callback,
    ) -> Result<Progress, &'static str> {
        let variant = login.variant.as_deref();
        let context = self.login_context(variant);
        let credential = match &mut login.flow {
            Flow::Browser { verifier, start } => {
                let code = callback.0.ok_or("missing authorization code")?;
                let oauth = self
                    .channel
                    .oauth_authorization_code()
                    .ok_or("authorization code not supported")?;
                oauth
                    .exchange(
                        context,
                        AuthorizationCode {
                            code: &code,
                            redirect_uri: &start.redirect_uri,
                            code_verifier: verifier,
                            state: &login.state,
                            provider_state: &start.provider_state,
                        },
                    )
                    .await
                    .map_err(|_| "authorization exchange failed")?
            }
            Flow::Device { auth, next } => {
                if auth.expires_at_ms.is_some_and(|at| {
                    at <= SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as i64
                }) {
                    return Err("device authorization expired");
                }
                if let Some(delay) = next.checked_duration_since(Instant::now()) {
                    return Ok(Progress::Pending(delay.as_secs() + 1));
                }
                let oauth = self
                    .channel
                    .oauth_device_code()
                    .ok_or("device code not supported")?;
                match oauth
                    .poll(context, auth)
                    .await
                    .map_err(|_| "device polling failed")?
                {
                    DevicePoll::Ready(credential) => credential,
                    DevicePoll::Denied => return Err("device authorization denied"),
                    DevicePoll::Expired => return Err("device authorization expired"),
                    status => {
                        if let DevicePoll::SlowDown { interval_secs } = status {
                            auth.interval_secs = interval_secs;
                        }
                        *next = poll_time(auth.interval_secs)?;
                        return Ok(Progress::Pending(auth.interval_secs));
                    }
                }
            }
        };
        let acquired = self.channel.acquired_credential(variant, credential);
        Ok(Progress::Ready(Material {
            auth_kind: acquired.auth_kind.unwrap_or_else(|| "oauth".into()),
            secret: acquired.secret,
            metadata: acquired.metadata,
            expires_at_ms: acquired.expires_at_ms,
        }))
    }
}

fn poll_time(interval: u64) -> Result<Instant, &'static str> {
    Instant::now()
        .checked_add(Duration::from_secs(interval.max(1)))
        .ok_or("invalid device polling interval")
}
